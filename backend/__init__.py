"""Video/Audio compression script package initialization."""

__version__ = "1.0.6"

__all__ = [
    "analyze_audio_volume_service",
    "analyze_volume_service",
    "models",
]

from . import models
from .audio import analyze_audio_volume_service
from .video import analyze_volume_service
