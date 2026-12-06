"""Audio compression functionality.

This module provides both CLI-oriented functions and service-layer functions
for audio compression. The service layer functions return structured results
without side effects (print/exit), making them suitable for API and GUI use.
"""

from pathlib import Path

from .config import (
    TARGET_VOLUME_LEVEL,
)
from .ffmpeg import get_audio_info_safe
from .models import (
    VolumeAnalysisResult,
)
from .volume import (
    analyze_volume_level,
)

__all__ = [
    "analyze_audio_volume_service",
    "get_audio_info_safe",
]


def analyze_audio_volume_service(
    input_path: str | Path,
    ffmpeg_path: str = "ffmpeg",
) -> VolumeAnalysisResult:
    """Analyze volume level of audio file (service layer).

    Args:
        input_path: Input audio file path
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
            target_level=TARGET_VOLUME_LEVEL,
        )

    volume_info = analyze_volume_level(input_path, ffmpeg_path)

    return VolumeAnalysisResult(
        mean_volume=volume_info["mean_volume"],
        max_volume=volume_info["max_volume"],
        recommended_gain=volume_info["recommended_gain"],
        target_level=TARGET_VOLUME_LEVEL,
    )
