"""Video compression functionality.

This module provides both CLI-oriented functions and service-layer functions
for video compression. The service layer functions return structured results
without side effects (print/exit), making them suitable for API and GUI use.

Two compression modes are supported:

* ``crf`` - constant quality in a single pass (the historical behaviour).
* ``target_size`` - two-pass VBR towards a byte budget supplied either as an
  absolute size or as a percentage of the input file size.
"""

import logging
import threading
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .config import (
    DEFAULT_OUTPUT_CONTAINER,
    OUTPUT_CONTAINERS,
)
from .ffmpeg import get_video_info_safe
from .models import (
    ProgressEvent,
    VideoCompressionParams,
    VolumeAnalysisResult,
)
from .size_target import (
    SizeTarget,
    TargetBitratePlan,
    resolve_audio_bitrate_for_budget,
    resolve_target_bitrate,
)
from .utils import (
    normalize_output_container,
)
from .volume import (
    analyze_volume_level,
)

__all__ = [
    "analyze_volume_service",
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
