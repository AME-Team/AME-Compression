"""Video compression functionality.

This module provides both CLI-oriented functions and service-layer functions
for video compression. The service layer functions return structured results
without side effects (print/exit), making them suitable for API and GUI use.

Two compression modes are supported:

* ``crf`` - constant quality in a single pass (the historical behaviour).
* ``target_size`` - two-pass VBR towards a byte budget supplied either as an
  absolute size or as a percentage of the input file size.
"""

import contextlib
import logging
import subprocess
import tempfile
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .config import (
    AUDIO_CODEC,
    COMPRESSION_MODE_TARGET_SIZE,
    DEFAULT_CRF,
    DEFAULT_OUTPUT_CONTAINER,
    OUTPUT_CONTAINERS,
    PIX_FMT_10BIT,
    SVT_AV1_VISUAL_TUNING_PARAMS,
    TWO_PASS_FIRST_PASS_SHARE,
    VIDEO_CODEC,
    VIDEO_PRESET,
)
from .ffmpeg import get_video_info_safe
from .models import (
    CompressionStatus,
    ProgressEvent,
    VideoCompressionParams,
    VideoCompressionResult,
    VolumeAnalysisResult,
)
from .progress_handler import (
    ProgressParser,
)
from .size_target import (
    SizeTarget,
    TargetBitratePlan,
    TargetSizeError,
    resolve_audio_bitrate_for_budget,
    resolve_target_bitrate,
)
from .utils import (
    calculate_scaled_resolution,
    normalize_output_container,
)
from .volume import (
    analyze_volume_level,
    build_audio_filter,
    resolve_volume_gain,
)

__all__ = [
    "analyze_volume_service",
    "compress_video_service",
    "get_video_info_safe",
    "resolve_output_container",
    "resolve_target_plan",
]

logger = logging.getLogger(__name__)

# Statistics accumulated while an encode runs (average speed / fps reporting).
Stats = dict[str, list[float]]

# How many non-progress output lines are kept to classify a failure.
_LOG_TAIL_LINES = 40

# How many `<stem>_compressed_<n>.<ext>` names are tried before giving up.
_MAX_OUTPUT_NAME_ATTEMPTS = 1000

# Output names handed out to jobs in this process. Two parallel jobs that share
# a stem would otherwise resolve to the same path before either file exists.
_RESERVED_OUTPUT_PATHS: set[Path] = set()
_RESERVED_OUTPUT_PATHS_LOCK = threading.Lock()

# FFmpeg/SVT-AV1 rejections of ``-svtav1-params``. A retry only happens when a
# single output line mentions one of the keys *and* a rejection phrase, so an
# unrelated "invalid data" error that happens to sit next to an SVT config line
# (which always lists "tune") cannot trigger a second, expensive encode.
_TUNING_OPTION_KEYS = ("svtav1-params", "tune", "enable-qm")
_TUNING_REJECTION_MARKERS = (
    "unknown",
    "unrecognized",
    "invalid",
    "not supported",
    "error parsing",
)


class CompressionError(RuntimeError):
    """Internal control-flow signal carrying a user-facing failure message."""


@dataclass(frozen=True)
class PassProgress:
    """Where a single FFmpeg invocation sits inside the whole job.

    Attributes:
        offset: Overall progress (%) at which this invocation starts.
        span: Share of the overall progress (%) this invocation covers.
        index: 1-based pass number (0 for single-pass encodes).
        total: Total number of passes.
    """

    offset: float = 0.0
    span: float = 100.0
    index: int = 0
    total: int = 0

    def map_event(self, event: ProgressEvent) -> ProgressEvent:
        """Map a per-pass progress event onto the overall job progress."""
        event.percent = self.offset + (event.percent * self.span / 100)
        event.pass_index = self.index
        event.pass_total = self.total
        return event


@dataclass(frozen=True)
class EncodeOutcome:
    """Result of running the encode command(s) for one job.

    Attributes:
        exit_code: Last FFmpeg exit code, or ``None`` when cancelled.
        scaled_resolution: Resolution of the output, if it was scaled.
        label: Human-readable name of the step that produced ``exit_code``.
        output: Last non-progress output lines of the failing invocation.
    """

    exit_code: int | None
    scaled_resolution: tuple[int, int] | None
    label: str = "FFmpeg"
    output: tuple[str, ...] = ()


@dataclass
class JobContext:
    """Everything the encoder needs to know about the source file.

    Attributes:
        video_info: Probed source information.
        input_size: Size of the input file in bytes.
        total_duration: Media duration in seconds.
        stats: Mutable accumulator for average fps / speed.
        plan: Resolved bitrate budget when targeting a size, else ``None``.
    """

    video_info: dict[str, Any]
    input_size: int
    total_duration: float
    stats: Stats = field(
        default_factory=lambda: {"fps_list": [], "speed_list": [], "frame_list": []}
    )
    plan: TargetBitratePlan | None = None


@dataclass
class EncodeSink:
    """Mutable side-channel for one FFmpeg invocation.

    Attributes:
        stats: Statistics shared with the job (fps / speed accumulation).
        output_tail: Last non-progress output lines, used to classify failures.
    """

    stats: Stats
    output_tail: list[str] = field(default_factory=list[str])


def format_bitrate(bitrate: int | float | str | None) -> str:
    """Format bitrate to human readable string."""
    if bitrate is None:
        return "Unknown"
    try:
        bitrate = int(bitrate)
        if bitrate >= 1000000:
            return f"{bitrate / 1000000:.2f} Mbps"
        elif bitrate >= 1000:
            return f"{bitrate / 1000:.0f} kbps"
        else:
            return f"{bitrate} bps"
    except (ValueError, TypeError):
        return "Unknown"


def format_duration(seconds: float | str | None) -> str:
    """Format duration seconds to HH:MM:SS.ms format."""
    if seconds is None:
        return "Unknown"
    try:
        seconds = float(seconds)
        hours = int(seconds // 3600)
        minutes = int((seconds % 3600) // 60)
        secs = seconds % 60
        if hours > 0:
            return f"{hours:02d}:{minutes:02d}:{secs:06.3f}"
        else:
            return f"{minutes:02d}:{secs:06.3f}"
    except (ValueError, TypeError):
        return "Unknown"


def format_file_size(size_bytes: float | str | None) -> str:
    """Format file size to human readable string."""
    if size_bytes is None:
        return "Unknown"
    try:
        size_bytes = float(size_bytes)
        for unit in ["B", "KB", "MB", "GB", "TB"]:
            if size_bytes < 1024.0:
                return f"{size_bytes:.2f} {unit}"
            size_bytes /= 1024.0
        return f"{size_bytes:.2f} PB"
    except (ValueError, TypeError):
        return "Unknown"


def _get_scaled_resolution(
    params: VideoCompressionParams, video_info: dict[str, Any]
) -> tuple[int, int] | None:
    """Calculate scaled resolution based on params and video info."""
    w_val = video_info.get("width")
    h_val = video_info.get("height")
    original_width = int(w_val) if w_val is not None else None
    original_height = int(h_val) if h_val is not None else None

    custom_max_width = None
    custom_max_height = None
    if params.resolution:
        with contextlib.suppress(ValueError):
            res_parts = params.resolution.lower().split("x")
            if len(res_parts) == 2:
                custom_max_width = int(res_parts[0])
                custom_max_height = int(res_parts[1])

    if original_width is not None and original_height is not None:
        return calculate_scaled_resolution(
            original_width, original_height, custom_max_width, custom_max_height
        )
    return None


def _build_video_filters(params: VideoCompressionParams, video_info: dict[str, Any]) -> list[str]:
    """Build the filter list shared by every compression mode."""
    scaled_res = _get_scaled_resolution(params, video_info)
    video_filters: list[str] = []
    if scaled_res:
        video_filters.append(f"scale={scaled_res[0]}:{scaled_res[1]}")
    if params.max_fps is not None:
        video_filters.append(f"fps={params.max_fps}")
    return video_filters


def _resolve_audio_bitrate(params: VideoCompressionParams) -> str:
    """Return the effective audio bitrate, clamped to the supported maximum."""
    return resolve_audio_bitrate_for_budget(params.audio_bitrate)


def resolve_output_container(value: str | None) -> str:
    """Return a supported output container identifier.

    The service layer is also reachable from the CLI, so an unknown value falls
    back to the default instead of raising. The API rejects such a value with a
    400 before a job is started.
    """
    if value is None:
        return DEFAULT_OUTPUT_CONTAINER
    container = normalize_output_container(value)
    if container in OUTPUT_CONTAINERS:
        return container
    # The service layer is reachable from the CLI, where nothing else validates
    # the value; say so instead of silently writing a different container.
    logger.warning(
        "Unsupported output container %r; falling back to %s", value, DEFAULT_OUTPUT_CONTAINER
    )
    return DEFAULT_OUTPUT_CONTAINER


def _resolve_output_path(params: VideoCompressionParams) -> Path:
    """Resolve a unique output path using the selected container's extension.

    The extension always follows ``output_container``, never the input file: an
    AV1 + AAC stream cannot be stored in WebM or the legacy containers. A
    default name never overwrites an existing file (two inputs that share a
    stem would otherwise collide), and an explicit path that points at the
    source or one of its hard links is renamed instead.
    """
    input_path = Path(params.input_path)
    suffix = f".{params.output_container}"
    if not params.output_path:
        candidate = input_path.parent / f"{input_path.stem}_compressed{suffix}"
        return _unique_output_path(candidate)
    output_path = Path(params.output_path)
    if output_path.suffix.lower() != suffix:
        output_path = output_path.with_suffix(suffix)
    if not _is_same_file(output_path, input_path):
        return output_path
    candidate = output_path.with_name(f"{output_path.stem}_compressed{suffix}")
    return _unique_output_path(candidate)


def _unique_output_path(candidate: Path) -> Path:
    """Return an unused name and reserve it for this job.

    ``clip.mp4`` and ``clip.webm`` both resolve to ``clip_compressed.mp4``, and
    that name may itself be another input. A default name therefore never
    overwrites an existing file: a counter is appended until a free name is
    found, so no run can truncate its own source or an earlier result.

    Names are reserved in-process as well. Jobs run in background threads, so
    two runs that share a stem would otherwise pick the same name before either
    FFmpeg process has created the file.
    """
    with _RESERVED_OUTPUT_PATHS_LOCK:
        for counter in range(1, _MAX_OUTPUT_NAME_ATTEMPTS + 1):
            name = (
                candidate
                if counter == 1
                else candidate.with_name(f"{candidate.stem}_{counter}{candidate.suffix}")
            )
            if not name.exists() and name not in _RESERVED_OUTPUT_PATHS:
                _RESERVED_OUTPUT_PATHS.add(name)
                return name
    msg = (
        "出力ファイル名を確保できませんでした。"
        "同名のファイルが多すぎます。既存のファイルを整理してから再試行してください。"
    )
    raise CompressionError(msg)


def _release_output_reservation(output_path: str | Path | None) -> None:
    """Return a reserved output name to the pool once the job has finished.

    After a successful encode the file exists, so the name is no longer needed;
    after a failed one the partial output has been removed, and the name may be
    reused by a later run.
    """
    if not output_path:
        return
    with _RESERVED_OUTPUT_PATHS_LOCK:
        _RESERVED_OUTPUT_PATHS.discard(Path(output_path))


def _is_same_file(first: Path, second: Path) -> bool:
    """Return True when both paths refer to the same file on disk.

    ``Path.resolve`` only normalises the spelling, so a hard link or a
    case-insensitive file system (Windows) can hand back two different strings
    for the same file. Identity is therefore asked from the file system first;
    only a path that does not exist yet falls back to the spelling comparison.
    Any other failure (permissions, I/O) counts as "same file" so the caller
    renames the output instead of risking the source.
    """
    try:
        return first.samefile(second)
    except FileNotFoundError:
        return first.resolve() == second.resolve()
    except OSError:
        return True


def _container_args(output_path: Path | None) -> list[str]:
    """Return the muxer arguments for the resolved output container."""
    if output_path is None or output_path.suffix.lower() != ".mp4":
        return []
    # Fast start moves the MP4 index to the front, so playback (and the
    # comparison slider) can start before the whole file has been read.
    return ["-movflags", "+faststart"]


def _prepare_audio_args(params: VideoCompressionParams) -> list[str]:
    """Prepare FFmpeg audio arguments."""
    if not params.audio_enabled:
        return ["-an"]

    input_path = Path(params.input_path)
    audio_bitrate = _resolve_audio_bitrate(params)

    # Resolve volume gain
    gain_db = resolve_volume_gain(params.volume_gain_db, input_path, params.ffmpeg_path)

    args: list[str] = []
    audio_filter = build_audio_filter(gain_db, params.denoise_level)
    if audio_filter:
        args.extend(["-af", audio_filter])
    args.extend(["-c:a", AUDIO_CODEC, "-b:a", audio_bitrate])
    return args


def _video_codec_args(params: VideoCompressionParams, video_kbps: int | None) -> list[str]:
    """Build codec arguments for CRF (``video_kbps is None``) or VBR encoding.

    The perceptual tuning and pixel-format arguments are appended here so the
    two-pass passes share them: statistics written by pass 1 only apply to
    pass 2 when both use the same encoder settings.
    """
    preset = params.preset if params.preset is not None else VIDEO_PRESET
    args = ["-c:v", VIDEO_CODEC]
    if video_kbps is None:
        crf = params.crf if params.crf is not None else DEFAULT_CRF
        args.extend(["-crf", str(crf), "-b:v", "0"])
    else:
        args.extend(["-b:v", f"{video_kbps}k"])
    args.extend(["-preset", str(preset)])
    args.extend(_visual_tuning_args(params))
    args.extend(_pixel_format_args(params))
    return args


def _visual_tuning_args(params: VideoCompressionParams) -> list[str]:
    """Return the SVT-AV1 perceptual tuning arguments (empty when disabled)."""
    if not params.visual_tuning:
        return []
    return ["-svtav1-params", ":".join(SVT_AV1_VISUAL_TUNING_PARAMS)]


def _pixel_format_args(params: VideoCompressionParams) -> list[str]:
    """Return the 10-bit pixel format argument, or nothing to keep the source depth.

    libsvtav1 accepts only 4:2:0 formats (``yuv420p`` / ``yuv420p10le``), so a
    4:2:2 or 4:4:4 source is converted to 4:2:0 whether or not this option is
    enabled; the flag changes the bit depth only.
    """
    if not params.ten_bit:
        return []
    return ["-pix_fmt", PIX_FMT_10BIT]


def _prepare_video_command(
    params: VideoCompressionParams,
    video_info: dict[str, Any],
) -> tuple[list[str], tuple[int, int] | None]:
    """Prepare the single-pass (CRF) FFmpeg command for video compression."""
    input_path = Path(params.input_path)
    output_path = Path(params.output_path) if params.output_path else None

    scaled_res = _get_scaled_resolution(params, video_info)

    cmd = [params.ffmpeg_path, "-i", str(input_path), "-y"]

    video_filters = _build_video_filters(params, video_info)
    if video_filters:
        cmd.extend(["-vf", ",".join(video_filters)])

    cmd.extend(_video_codec_args(params, None))
    cmd.extend(_prepare_audio_args(params))
    cmd.extend(_container_args(output_path))
    cmd.append(str(output_path))
    return cmd, scaled_res


def _prepare_two_pass_commands(
    params: VideoCompressionParams,
    video_info: dict[str, Any],
    plan: TargetBitratePlan,
    passlogfile: Path,
) -> tuple[list[str], list[str], tuple[int, int] | None]:
    """Prepare the pass 1 / pass 2 FFmpeg commands for a target-size encode.

    Pass 1 analyses the clip (video only, output discarded) and writes the
    statistics file consumed by pass 2. Both passes must use the same filters
    and encoder settings, otherwise the statistics do not apply.

    Args:
        params: Compression parameters.
        video_info: Probed source information.
        plan: Resolved bitrate budget.
        passlogfile: Path prefix for FFmpeg's two-pass statistics files.

    Returns:
        A tuple of ``(pass1_command, pass2_command, scaled_resolution)``.
    """
    input_path = Path(params.input_path)
    output_path = Path(params.output_path) if params.output_path else None
    scaled_res = _get_scaled_resolution(params, video_info)
    video_filters = _build_video_filters(params, video_info)

    def _base(pass_index: int) -> list[str]:
        cmd = [params.ffmpeg_path, "-i", str(input_path), "-y"]
        if video_filters:
            cmd.extend(["-vf", ",".join(video_filters)])
        cmd.extend(_video_codec_args(params, plan.video_kbps))
        cmd.extend(["-pass", str(pass_index), "-passlogfile", str(passlogfile)])
        return cmd

    pass1 = _base(1)
    pass1.extend(["-an", "-sn", "-dn", "-f", "null", "-"])

    pass2 = _base(2)
    pass2.extend(["-sn", "-dn"])
    pass2.extend(_prepare_audio_args(params))
    pass2.extend(_container_args(output_path))
    pass2.append(str(output_path))
    return pass1, pass2, scaled_res


def _handle_video_progress(
    line: str,
    params: VideoCompressionParams,
    parser: ProgressParser,
    sink: EncodeSink,
    progress: PassProgress,
) -> None:
    """Handle a single line of output from FFmpeg."""
    event = parser.parse_line(line)
    if event:
        if event.fps > 0:
            sink.stats["fps_list"].append(event.fps)
            sink.stats["speed_list"].append(event.speed)
            sink.stats["frame_list"].append(float(event.frame))
        if params.on_progress:
            params.on_progress(progress.map_event(event))
        return
    sink.output_tail.append(line.rstrip())
    if len(sink.output_tail) > _LOG_TAIL_LINES:
        sink.output_tail[:] = sink.output_tail[-_LOG_TAIL_LINES:]
    if params.on_output:
        params.on_output(line)


def _run_ffmpeg(
    cmd: list[str],
    params: VideoCompressionParams,
    sink: EncodeSink,
    total_duration: float,
    progress: PassProgress | None = None,
) -> int | None:
    """Run one FFmpeg invocation while streaming progress.

    Args:
        cmd: Full command line.
        params: Compression parameters (progress/cancellation callbacks).
        sink: Statistics accumulator and failure-output sink.
        total_duration: Media duration used for progress calculation.
        progress: Progress mapping for this invocation (None = whole job).

    Returns:
        The process exit code, or ``None`` when cancellation was requested.
    """
    mapping = progress if progress is not None else PassProgress()
    process = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        stdin=subprocess.DEVNULL,
        encoding="utf-8",
        errors="replace",
    )
    try:
        parser = ProgressParser(total_duration)
        parser.set_start_time(time.time())
        if process.stdout:
            for line in process.stdout:
                if params.cancellation_source and params.cancellation_source.is_cancelled:
                    process.terminate()
                    return None
                _handle_video_progress(line, params, parser, sink, mapping)
        process.wait()
        return process.returncode
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait()


def _remove_passlog(passlogfile: Path) -> None:
    """Delete the FFmpeg two-pass statistics files (best effort)."""
    parent = passlogfile.parent
    prefix = passlogfile.name
    if not parent.is_dir():
        return
    for candidate in parent.glob(f"{prefix}*"):
        with contextlib.suppress(OSError):
            candidate.unlink()


def _average(values: list[float]) -> float:
    """Return the arithmetic mean, or 0.0 for an empty list."""
    return sum(values) / len(values) if values else 0.0


def resolve_target_plan(
    params: VideoCompressionParams, input_size: int, total_duration: float
) -> TargetBitratePlan:
    """Resolve the two-pass bitrate plan for a target-size request.

    Public so the API layer and the tests can assert that the job-time check
    rejects an unreachable target with the same message as the request check.
    """
    return resolve_target_bitrate(
        input_size=input_size,
        duration=total_duration,
        audio_bitrate=_resolve_audio_bitrate(params),
        target=SizeTarget(
            size_bytes=params.target_size_bytes,
            percent=params.target_size_percent,
        ),
        audio_enabled=params.audio_enabled,
    )


def _build_context(params: VideoCompressionParams) -> JobContext:
    """Validate the input and build the job context.

    Raises:
        CompressionError: If the input cannot be compressed.
    """
    input_path = Path(params.input_path)
    if not input_path.exists():
        msg = f"Input file '{input_path}' does not exist"
        raise CompressionError(msg)

    params.output_container = resolve_output_container(params.output_container)
    params.output_path = _resolve_output_path(params)

    video_info = get_video_info_safe(input_path, params.ffprobe_path)
    if not video_info:
        msg = "Could not retrieve video information"
        raise CompressionError(msg)

    ctx = JobContext(
        video_info=video_info,
        input_size=input_path.stat().st_size,
        total_duration=video_info["duration"] or 0,
    )

    if params.compression_mode == COMPRESSION_MODE_TARGET_SIZE:
        try:
            ctx.plan = resolve_target_plan(params, ctx.input_size, ctx.total_duration)
        except TargetSizeError as exc:
            raise CompressionError(str(exc)) from exc
    return ctx


def _encode_single_pass(params: VideoCompressionParams, ctx: JobContext) -> EncodeOutcome:
    """Encode with CRF in one pass."""
    cmd, scaled_res = _prepare_video_command(params, ctx.video_info)
    sink = EncodeSink(stats=ctx.stats)
    code = _run_ffmpeg(cmd, params, sink, ctx.total_duration)
    return EncodeOutcome(
        exit_code=code, scaled_resolution=scaled_res, output=tuple(sink.output_tail)
    )


def _encode_two_pass(params: VideoCompressionParams, ctx: JobContext) -> EncodeOutcome:
    """Encode towards a bitrate budget with two passes (VBR)."""
    if ctx.plan is None:
        msg = "two-pass encode requested without a bitrate plan"
        raise CompressionError(msg)

    passlog_dir = Path(tempfile.mkdtemp(prefix="ame_passlog_"))
    passlogfile = passlog_dir / "pass"
    # Pass 1 only analyses the clip and runs much faster than the real encode, so
    # its fps/speed would skew the averages reported for the job; keep them apart.
    analysis_stats: Stats = {"fps_list": [], "speed_list": [], "frame_list": []}
    try:
        pass1, pass2, scaled_res = _prepare_two_pass_commands(
            params, ctx.video_info, ctx.plan, passlogfile
        )
        pass1_sink = EncodeSink(stats=analysis_stats)
        code = _run_ffmpeg(
            pass1,
            params,
            pass1_sink,
            ctx.total_duration,
            PassProgress(offset=0.0, span=TWO_PASS_FIRST_PASS_SHARE, index=1, total=2),
        )
        if code is None or code != 0:
            return EncodeOutcome(
                code, scaled_res, label="パス 1 (解析)", output=tuple(pass1_sink.output_tail)
            )
        pass2_sink = EncodeSink(stats=ctx.stats)
        code = _run_ffmpeg(
            pass2,
            params,
            pass2_sink,
            ctx.total_duration,
            PassProgress(
                offset=TWO_PASS_FIRST_PASS_SHARE,
                span=100.0 - TWO_PASS_FIRST_PASS_SHARE,
                index=2,
                total=2,
            ),
        )
        return EncodeOutcome(
            code, scaled_res, label="パス 2 (本エンコード)", output=tuple(pass2_sink.output_tail)
        )
    finally:
        _remove_passlog(passlogfile)
        with contextlib.suppress(OSError):
            passlog_dir.rmdir()


def _success_result(
    params: VideoCompressionParams,
    ctx: JobContext,
    outcome: EncodeOutcome,
    output_size: int,
) -> VideoCompressionResult:
    """Build the success result shared by both compression modes."""
    output_path = params.output_path
    scaled_res = outcome.scaled_resolution
    plan = ctx.plan
    return VideoCompressionResult(
        status=CompressionStatus.SUCCESS,
        input_path=str(params.input_path),
        output_path=str(output_path) if output_path else None,
        input_size=ctx.input_size,
        output_size=output_size,
        compression_ratio=(1 - output_size / ctx.input_size) * 100 if ctx.input_size else 0.0,
        duration=ctx.total_duration,
        width=scaled_res[0] if scaled_res else ctx.video_info.get("width"),
        height=scaled_res[1] if scaled_res else ctx.video_info.get("height"),
        fps=params.max_fps or ctx.video_info.get("fps"),
        video_codec=VIDEO_CODEC,
        audio_codec=AUDIO_CODEC if params.audio_enabled else "",
        crf=params.crf if params.crf is not None else DEFAULT_CRF,
        preset=params.preset if params.preset is not None else VIDEO_PRESET,
        compression_mode=params.compression_mode,
        video_bitrate_kbps=plan.video_kbps if plan else 0,
        target_size_bytes=plan.target_bytes if plan else 0,
        target_size_achieved=output_size <= plan.target_bytes if plan else False,
        visual_tuning=params.visual_tuning,
        ten_bit=params.ten_bit,
        metadata={
            "avg_fps": _average(ctx.stats["fps_list"]),
            "avg_speed": _average(ctx.stats["speed_list"]),
            "total_kbps": plan.total_kbps if plan else 0.0,
            "audio_kbps": plan.audio_kbps if plan else 0,
            "video_only_bytes": plan.video_only_bytes if plan else 0,
        },
    )


def _cancelled_result(params: VideoCompressionParams, ctx: JobContext) -> VideoCompressionResult:
    """Build the result returned when a job is cancelled mid-encode."""
    return VideoCompressionResult(
        status=CompressionStatus.CANCELLED,
        input_path=str(params.input_path),
        output_path=str(params.output_path),
        input_size=ctx.input_size,
        duration=ctx.total_duration,
    )


def _failure(message: str, input_path: Path) -> VideoCompressionResult:
    """Build a failed result with a user-facing message."""
    return VideoCompressionResult(
        status=CompressionStatus.FAILED,
        input_path=str(input_path),
        error_message=message,
    )


def _discard_output(params: VideoCompressionParams) -> None:
    """Remove a partially written output file (best effort).

    A cancelled or failed encode leaves a truncated container behind; keeping it
    would let the user mistake a broken file for a successful result.
    """
    if not params.output_path:
        return
    output_path = Path(params.output_path)
    input_path = Path(params.input_path)
    # Never delete the source: a caller may (accidentally) point the output at it.
    if output_path.resolve() == input_path.resolve():
        return
    with contextlib.suppress(OSError):
        output_path.unlink(missing_ok=True)


def _finalize(
    params: VideoCompressionParams, ctx: JobContext, outcome: EncodeOutcome
) -> VideoCompressionResult:
    """Turn an encode outcome into the final result.

    Raises:
        CompressionError: If the encode did not produce a usable output.
    """
    if outcome.exit_code is None:
        _discard_output(params)
        return _cancelled_result(params, ctx)
    if outcome.exit_code != 0:
        _discard_output(params)
        msg = (
            f"{outcome.label} が異常終了しました (exit code {outcome.exit_code})。"
            "出力先の空き容量、入力ファイルの破損、FFmpeg のコーデック対応を確認してください。"
        )
        raise CompressionError(msg)

    if params.output_path is None:
        msg = "output path was not resolved before encoding"
        raise CompressionError(msg)
    output_path = Path(params.output_path)
    if not output_path.exists():
        msg = "FFmpeg finished but no output file was produced"
        raise CompressionError(msg)
    return _success_result(params, ctx, outcome, output_path.stat().st_size)


def _disable_visual_tuning(params: VideoCompressionParams, label: str) -> None:
    """Drop the perceptual tuning arguments after a failed encode.

    ``-svtav1-params tune=0:enable-qm=1`` is rejected by SVT-AV1 builds older
    than the options, which fails the whole job. Retrying once without the
    parameters keeps the encode working on those installs instead of crashing.
    """
    logger.warning(
        "%s failed with -svtav1-params %s; retrying without perceptual tuning",
        label,
        ":".join(SVT_AV1_VISUAL_TUNING_PARAMS),
    )
    params.visual_tuning = False


def _mentions_tuning_rejection(output: tuple[str, ...]) -> bool:
    """Return True when a single output line rejects a tuning key."""
    for line in output:
        lowered = line.lower()
        if any(key in lowered for key in _TUNING_OPTION_KEYS) and any(
            marker in lowered for marker in _TUNING_REJECTION_MARKERS
        ):
            return True
    return False


def _should_retry_without_tuning(params: VideoCompressionParams, outcome: EncodeOutcome) -> bool:
    """Return True only when the encoder rejected the tuning parameters.

    A cancelled job, a signal-terminated process (negative exit code) and
    failures that never mention the SVT-AV1 options (corrupt input, full disk,
    unsupported pixel format) must not trigger a second, expensive encode.
    """
    if not params.visual_tuning:
        return False
    if outcome.exit_code is None or outcome.exit_code <= 0:
        return False
    if params.cancellation_source is not None and params.cancellation_source.is_cancelled:
        return False
    return _mentions_tuning_rejection(outcome.output)


def _encode(params: VideoCompressionParams, ctx: JobContext) -> EncodeOutcome:
    """Run the encode for the resolved mode, falling back once on tuning errors."""
    encode = _encode_single_pass if ctx.plan is None else _encode_two_pass
    outcome = encode(params, ctx)
    if _should_retry_without_tuning(params, outcome):
        _disable_visual_tuning(params, outcome.label)
        outcome = encode(params, ctx)
    return outcome


def compress_video_service(**kwargs: Any) -> VideoCompressionResult:
    """Compress video using FFmpeg with AV1 codec (service layer)."""
    # kwargs are caller-supplied (API / CLI), so validate the path before the
    # dataclass is built: a None here would otherwise raise TypeError in Path().
    if not kwargs.get("input_path"):
        return VideoCompressionResult(
            status=CompressionStatus.FAILED,
            input_path="",
            error_message="input_path is required",
        )

    params = VideoCompressionParams(**kwargs)
    input_path = Path(params.input_path)
    resolved_output_path: Path | None = None
    try:
        ctx = _build_context(params)
        resolved_output_path = Path(params.output_path) if params.output_path else None
        outcome = _encode(params, ctx)
        return _finalize(params, ctx, outcome)
    except CompressionError as exc:
        return _failure(str(exc), input_path)
    except Exception as exc:
        # KeyboardInterrupt / SystemExit derive from BaseException, so they are
        # not caught here; every other failure becomes a user-facing message.
        return _failure(str(exc), input_path)
    finally:
        _release_output_reservation(resolved_output_path)


def analyze_volume_service(
    input_path: str | Path,
    ffmpeg_path: str = "ffmpeg",
) -> VolumeAnalysisResult:
    """Analyze volume level of media file (service layer).

    Args:
        input_path: Input media file path
        ffmpeg_path: Path to ffmpeg executable

    Returns:
        VolumeAnalysisResult with volume information
    """
    input_path = Path(input_path)

    if not input_path.exists():
        return VolumeAnalysisResult(
            mean_volume=None,
            max_volume=None,
            recommended_gain=None,
            target_level=-23.0,
        )

    volume_info = analyze_volume_level(input_path, ffmpeg_path)

    return VolumeAnalysisResult(
        mean_volume=volume_info["mean_volume"],
        max_volume=volume_info["max_volume"],
        recommended_gain=volume_info["recommended_gain"],
        target_level=-23.0,
    )
