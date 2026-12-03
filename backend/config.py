"""Configuration settings and constants for video compression."""

# ============================================
# Resolution Settings (4K = 3840x2160)
# ============================================
MAX_WIDTH = 3840  # Maximum width
MAX_HEIGHT = 2160  # Maximum height

# ============================================
# Video Codec Settings
# ============================================
VIDEO_CODEC = "libsvtav1"  # Video codec (SVT-AV1)
DEFAULT_CRF = 25  # CRF value (0-63, lower = higher quality/larger, higher = lower quality/smaller)
VIDEO_PRESET = 6  # Encoding speed preset (0-13, higher = faster)
DEFAULT_FPS = None  # Default FPS (None = keep original)
MAX_FPS = 120  # Maximum FPS

# ============================================
# SVT-AV1 Perceptual Tuning
# ============================================
# Options handed to FFmpeg as one ``-svtav1-params`` argument that make the
# rate-distortion optimisation follow human perception instead of objective
# quality metrics:
#
#   tune=0       - visual quality (VQ) tuning: bits are spent on the edges,
#                  texture and shading the eye follows instead of flattening
#                  the picture to raise PSNR/SSIM.
#   enable-qm=1  - quantisation matrices: high frequencies (where the eye is
#                  least sensitive) are coarsened while low/mid frequencies
#                  are protected, which suppresses mosquito noise at the same
#                  bitrate.
SVT_AV1_VISUAL_TUNING_PARAMS = ("tune=0", "enable-qm=1")
DEFAULT_VISUAL_TUNING = True

# 10-bit encoding. The encoder keeps 4x finer intermediate precision, which
# removes rounding drift and banding in gradients at low bitrates. Disabled by
# default: the output is AV1 Main profile 10-bit, which not every playback
# device decodes.
PIX_FMT_10BIT = "yuv420p10le"
DEFAULT_TEN_BIT = False

# ============================================
# Audio Codec Settings (for video)
# ============================================
AUDIO_CODEC = "aac"  # Audio codec (AAC)
DEFAULT_AUDIO_BITRATE = "192k"  # Default audio bitrate
MAX_AUDIO_BITRATE = 320  # Maximum audio bitrate in kbps
DEFAULT_AUDIO_ENABLED = True  # Audio enabled by default

# ============================================
# MP3 Codec Settings (for audio-only files)
# ============================================
MP3_CODEC = "libmp3lame"  # MP3 encoder
DEFAULT_MP3_BITRATE = "192k"  # Default MP3 bitrate
MP3_BITRATE_MIN = 16  # Minimum MP3 bitrate in kbps
MP3_BITRATE_MAX = 320  # Maximum MP3 bitrate in kbps

# ============================================
# Volume Adjustment Settings
# ============================================
DEFAULT_VOLUME_GAIN = None  # Default: disabled (None, or value like "2.0", "10dB", "auto")
TARGET_VOLUME_LEVEL = -16  # Target loudness in dB (standard for speech/dialogue)
MAX_VOLUME_LEVEL = -1  # Maximum volume level to prevent clipping (dB)

# ============================================
# Denoise Settings
# ============================================
DEFAULT_DENOISE = None  # Default: disabled (None or 0.0-1.0)
DENOISE_MIN = 0.0  # Minimum denoise level
DENOISE_MAX = 1.0  # Maximum denoise level
DEFAULT_DENOISE_LEVEL = 0.15  # Default denoise level when --denoise is used without value

# ============================================
# Supported File Extensions
# ============================================
VIDEO_EXTENSIONS = {
    ".mp4",
    ".mkv",
    ".avi",
    ".mov",
    ".wmv",
    ".flv",
    ".webm",
    ".m4v",
    ".ts",
    ".mts",
    ".m2ts",
}
AUDIO_EXTENSIONS = {
    ".mp3",
    ".wav",
    ".flac",
    ".aac",
    ".m4a",
    ".ogg",
    ".wma",
    ".ape",
    ".alac",
}

# ============================================
# Output Container Settings (video only)
# ============================================
# Video output is always AV1 video + AAC audio, a combination every common
# player opens from MP4 or Matroska. Containers such as WebM (Opus/Vorbis only)
# cannot store it, and the legacy ones (AVI, ASF/WMV, FLV, MPEG-TS) have poor
# player compatibility, so the output extension never follows the input.
OUTPUT_CONTAINERS = ("mp4", "mkv")
DEFAULT_OUTPUT_CONTAINER = "mp4"

# ============================================
# CRF Value Range
# ============================================
CRF_MIN = 0
CRF_MAX = 63

# ============================================
# Target Size (Two-Pass VBR) Settings
# ============================================
# Compression mode identifiers shared with the API / frontend.
COMPRESSION_MODE_CRF = "crf"
COMPRESSION_MODE_TARGET_SIZE = "target_size"

# Container / muxing overhead reserved when converting a byte target into a
# bitrate budget (mp4 index, container headers, per-track overhead).
# Measured on a 5 s sample: the 2-pass encode overshot the video+audio
# budget by roughly 2%, so 3% keeps the delivered file at or below target.
CONTAINER_OVERHEAD_RATIO = 0.03

# Below this the encoder cannot produce a usable picture; a target that
# leaves less than this for video is rejected with a user-facing error.
MIN_VIDEO_BITRATE_KBPS = 50

# Bounds for the absolute target size supplied by the user (megabytes).
TARGET_SIZE_MIN_MB = 1
TARGET_SIZE_MAX_MB = 1024 * 1024  # 1 TB guard rail

# Percentage of the ORIGINAL file size accepted for the percentage mode.
TARGET_SIZE_PERCENT_MIN = 1.0
TARGET_SIZE_PERCENT_MAX = 100.0

# Two-pass encoding progress split (percent of the whole job spent on pass 1).
TWO_PASS_FIRST_PASS_SHARE = 50.0

# ============================================
# Progress Bar Settings
# ============================================
PROGRESS_BAR_LENGTH = 30
