"""Integration test: a real WebM input is written as an AV1 + AAC MP4.

The unit tests stub the encoder; this test runs FFmpeg itself so a muxer that
cannot store the selected streams (WebM accepts Opus/Vorbis audio only) is
caught. It is skipped when FFmpeg lacks the required encoders.
"""

import shutil
import subprocess
from pathlib import Path

import pytest
from backend.video import compress_video_service

FFMPEG = shutil.which("ffmpeg")
FFPROBE = shutil.which("ffprobe")


def _supports(kind: str, name: str) -> bool:
    if FFMPEG is None:
        return False
    probe = subprocess.run(
        [FFMPEG, "-hide_banner", "-h", f"{kind}={name}"],
        capture_output=True,
        text=True,
        check=False,
    )
    return name in probe.stdout


@pytest.mark.skipif(
    FFMPEG is None
    or FFPROBE is None
    or not _supports("encoder", "libsvtav1")
    or not _supports("encoder", "libvpx-vp9")
    or not _supports("encoder", "libopus"),
    reason="ffmpeg with libsvtav1, libvpx-vp9 and libopus is required",
)
def test_webm_input_is_written_as_mp4(tmp_path: Path) -> None:
    """A real VP9 + Opus WebM must be compressed into an AV1 + AAC MP4."""
    source = tmp_path / "clip.webm"
    subprocess.run(
        [
            str(FFMPEG),
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=30:duration=3",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3",
            "-c:v",
            "libvpx-vp9",
            "-b:v",
            "200k",
            "-c:a",
            "libopus",
            "-y",
            str(source),
        ],
        check=True,
        capture_output=True,
    )

    result = compress_video_service(input_path=str(source), preset=12)

    assert result.is_success, result.error_message
    output = Path(result.output_path or "")
    assert output.suffix == ".mp4"
    assert output.is_file()
    formats = subprocess.run(
        [
            str(FFPROBE),
            "-v",
            "error",
            "-show_entries",
            "format=format_name",
            "-of",
            "default=nw=1:nk=1",
            str(output),
        ],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    assert "mp4" in formats
    codecs = subprocess.run(
        [
            str(FFPROBE),
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "csv=p=0",
            str(output),
        ],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.split()
    assert "av1" in codecs
    assert "aac" in codecs
