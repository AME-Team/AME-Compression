"""Tests for the MP4 / MKV output container restriction (Issue #287).

The video output is always AV1 + AAC, which WebM cannot store and the legacy
containers play poorly. The output extension therefore follows the selected
container instead of the input file.
"""

import logging
import os
from collections.abc import Generator
from pathlib import Path
from typing import Any
from unittest.mock import patch

import pytest
from backend import video
from backend.api.app import create_app
from backend.api.job_runner import job_runner
from backend.config import DEFAULT_OUTPUT_CONTAINER, OUTPUT_CONTAINERS
from backend.settings import SettingsManager
from flask.testing import FlaskClient

VIDEO_INFO: dict[str, Any] = {"duration": 4.0, "width": 320, "height": 240, "fps": 30.0}


def _fake_video_info(*_args: Any, **_kwargs: Any) -> dict[str, Any]:
    return dict(VIDEO_INFO)


class RecordingFfmpeg:
    """Stand-in for ``video._run_ffmpeg`` that records commands and writes output."""

    def __init__(self) -> None:
        self.calls: list[list[str]] = []

    def __call__(
        self,
        cmd: list[str],
        _params: Any,
        _sink: Any,
        _total_duration: float,
        _progress: Any = None,
    ) -> int:
        self.calls.append(cmd)
        target = Path(cmd[-1])
        if target.name != "-":
            target.write_bytes(b"\0" * 1024)
        return 0


@pytest.fixture(autouse=True)
def encoder(monkeypatch: pytest.MonkeyPatch) -> RecordingFfmpeg:
    fake = RecordingFfmpeg()
    monkeypatch.setattr(video, "get_video_info_safe", _fake_video_info)
    monkeypatch.setattr(video, "_run_ffmpeg", fake)
    return fake


def _source(tmp_path: Path, name: str) -> Path:
    path = tmp_path / name
    path.write_bytes(b"\0" * 4096)
    return path


class TestOutputPathResolution:
    def test_default_container_is_mp4(self) -> None:
        assert DEFAULT_OUTPUT_CONTAINER == "mp4"
        assert OUTPUT_CONTAINERS == ("mp4", "mkv")

    @pytest.mark.parametrize("suffix", [".webm", ".avi", ".mov", ".ts", ".wmv", ".flv"])
    def test_default_container_forces_mp4(self, tmp_path: Path, suffix: str) -> None:
        source = _source(tmp_path, f"clip{suffix}")

        result = video.compress_video_service(input_path=str(source))

        assert result.is_success, result.error_message
        assert result.output_path == str(tmp_path / "clip_compressed.mp4")
        assert Path(result.output_path or "").is_file()

    def test_mkv_selection_uses_mkv_and_skips_fast_start(
        self, tmp_path: Path, encoder: RecordingFfmpeg
    ) -> None:
        source = _source(tmp_path, "clip.webm")

        result = video.compress_video_service(input_path=str(source), output_container="mkv")

        assert result.is_success, result.error_message
        assert result.output_path == str(tmp_path / "clip_compressed.mkv")
        assert "-movflags" not in encoder.calls[0]

    def test_mp4_output_requests_fast_start(self, tmp_path: Path, encoder: RecordingFfmpeg) -> None:
        source = _source(tmp_path, "clip.webm")

        result = video.compress_video_service(input_path=str(source))

        assert result.is_success, result.error_message
        cmd = encoder.calls[0]
        assert cmd[-3:] == ["-movflags", "+faststart", str(tmp_path / "clip_compressed.mp4")]

    def test_explicit_extension_is_replaced(self, tmp_path: Path) -> None:
        source = _source(tmp_path, "clip.mkv")

        result = video.compress_video_service(
            input_path=str(source), output_path=str(tmp_path / "custom.webm")
        )

        assert result.is_success, result.error_message
        assert result.output_path == str(tmp_path / "custom.mp4")

    def test_explicit_output_matching_the_input_is_renamed(self, tmp_path: Path) -> None:
        source = _source(tmp_path, "clip.mp4")

        result = video.compress_video_service(input_path=str(source), output_path=str(source))

        assert result.is_success, result.error_message
        assert result.output_path == str(tmp_path / "clip_compressed.mp4")
        # The source must never be truncated by its own compression run.
        assert source.stat().st_size == 4096

    def test_unknown_container_falls_back_to_the_default(
        self, caplog: pytest.LogCaptureFixture
    ) -> None:
        with caplog.at_level(logging.WARNING, logger="backend.video"):
            assert video.resolve_output_container("webm") == "mp4"
        assert "webm" in caplog.text
        assert video.resolve_output_container(None) == "mp4"
        assert video.resolve_output_container("MKV") == "mkv"

    def test_unreadable_identity_is_treated_as_the_same_file(
        self, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        source = _source(tmp_path, "clip.mp4")

        def _unreadable(_self: Path, _other: Path) -> bool:
            msg = "permission denied"
            raise PermissionError(msg)

        monkeypatch.setattr(Path, "samefile", _unreadable)
        result = video.compress_video_service(input_path=str(source), output_path=str(source))

        assert result.is_success, result.error_message
        assert result.output_path == str(tmp_path / "clip_compressed.mp4")
        assert source.stat().st_size == 4096

    def test_hard_link_to_the_input_is_not_overwritten(self, tmp_path: Path) -> None:
        source = _source(tmp_path, "clip.mp4")
        alias = tmp_path / "alias.mp4"
        os.link(source, alias)

        result = video.compress_video_service(input_path=str(source), output_path=str(alias))

        assert result.is_success, result.error_message
        assert result.output_path == str(tmp_path / "alias_compressed.mp4")
        assert source.stat().st_size == 4096

    def test_same_stem_inputs_do_not_collide(self, tmp_path: Path) -> None:
        first = _source(tmp_path, "clip.mp4")
        second = _source(tmp_path, "clip.webm")

        first_result = video.compress_video_service(input_path=str(first))
        second_result = video.compress_video_service(input_path=str(second))

        assert first_result.is_success, first_result.error_message
        assert second_result.is_success, second_result.error_message
        assert first_result.output_path == str(tmp_path / "clip_compressed.mp4")
        assert second_result.output_path == str(tmp_path / "clip_compressed_2.mp4")

    def test_existing_output_is_not_overwritten(self, tmp_path: Path) -> None:
        source = _source(tmp_path, "clip.webm")
        existing = tmp_path / "clip_compressed.mp4"
        existing.write_bytes(b"keep me")

        result = video.compress_video_service(input_path=str(source))

        assert result.is_success, result.error_message
        assert result.output_path == str(tmp_path / "clip_compressed_2.mp4")
        assert existing.read_bytes() == b"keep me"

    def test_default_name_reservation_is_released(self, tmp_path: Path) -> None:
        source = _source(tmp_path, "clip.webm")

        first = video.compress_video_service(input_path=str(source))
        assert first.is_success, first.error_message
        output = Path(first.output_path or "")
        output.unlink()
        second = video.compress_video_service(input_path=str(source))

        assert second.is_success, second.error_message
        assert second.output_path == str(tmp_path / "clip_compressed.mp4")

    def test_input_named_like_an_output_is_not_destroyed(self, tmp_path: Path) -> None:
        source = _source(tmp_path, "clip_compressed.mp4")

        result = video.compress_video_service(input_path=str(source))

        assert result.is_success, result.error_message
        assert result.output_path == str(tmp_path / "clip_compressed_compressed.mp4")
        assert source.stat().st_size == 4096


@pytest.fixture
def client(settings_manager: SettingsManager) -> Generator[FlaskClient, None, None]:
    _ = settings_manager
    app = create_app({"TESTING": True})
    with app.test_client() as client:
        yield client


class TestVideoJobRequest:
    def _post(self, client: FlaskClient, payload: dict[str, Any]) -> tuple[Any, Any]:
        with (
            patch("backend.api.blueprints.jobs.Path.exists", return_value=True),
            patch(
                "backend.api.blueprints.jobs.job_runner.start_task", return_value="task-id"
            ) as start_task,
        ):
            response = client.post("/api/jobs/video", json=payload)
        return response, start_task

    def test_omitted_field_uses_mp4(self, client: FlaskClient) -> None:
        response, start_task = self._post(client, {"input_path": "test.webm"})

        assert response.status_code == 202
        assert start_task.call_args.kwargs["output_container"] == "mp4"

    def test_mkv_is_forwarded(self, client: FlaskClient) -> None:
        response, start_task = self._post(
            client, {"input_path": "test.webm", "output_container": "mkv"}
        )

        assert response.status_code == 202
        assert start_task.call_args.kwargs["output_container"] == "mkv"

    @pytest.mark.parametrize("value", ["webm", "avi", "", 1, ["mp4"]])
    def test_invalid_container_is_rejected(self, client: FlaskClient, value: Any) -> None:
        response, start_task = self._post(
            client, {"input_path": "test.webm", "output_container": value}
        )

        assert response.status_code == 400
        assert "output_container" in response.get_json()["error"]
        start_task.assert_not_called()

    def test_rejected_request_leaves_no_task(self, client: FlaskClient) -> None:
        with patch("backend.api.blueprints.jobs.Path.exists", return_value=True):
            client.post(
                "/api/jobs/video", json={"input_path": "test.webm", "output_container": "webm"}
            )

        assert job_runner.list_tasks() == []
