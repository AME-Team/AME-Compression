//! Compression constants shared by every crate.
//!
//! The values mirror `backend/config.py`. When a constant changes there it
//! must change here in the same commit until the Python backend is deleted.

/// Bytes in one mebibyte (1 MiB).
pub const MB_IN_BYTES: u64 = 1_048_576;

/// Maximum output width in pixels (4K UHD).
pub const MAX_WIDTH: u32 = 3840;

/// Maximum output height in pixels (4K UHD).
pub const MAX_HEIGHT: u32 = 2160;

/// Default CRF value for single-pass SVT-AV1 encoding.
pub const DEFAULT_CRF: u8 = 25;

/// Default SVT-AV1 speed preset; higher values encode faster.
pub const DEFAULT_PRESET: u8 = 6;

/// Lowest accepted CRF value (highest quality).
pub const CRF_MIN: u8 = 0;

/// Highest accepted CRF value (smallest file).
pub const CRF_MAX: u8 = 63;

/// Default audio bitrate inside a video file, in kbps.
pub const DEFAULT_AUDIO_BITRATE_KBPS: u32 = 192;

/// Ceiling for the audio bitrate inside a video file, in kbps.
pub const MAX_AUDIO_BITRATE_KBPS: u32 = 320;

/// Smallest accepted absolute target size in mebibytes.
pub const TARGET_SIZE_MIN_MB: u64 = 1;

/// Largest accepted absolute target size in mebibytes (1 TiB guard rail).
pub const TARGET_SIZE_MAX_MB: u64 = 1_048_576;

/// Smallest accepted percentage of the input file size.
pub const TARGET_SIZE_PERCENT_MIN: f64 = 1.0;

/// Largest accepted percentage of the input file size.
pub const TARGET_SIZE_PERCENT_MAX: f64 = 100.0;

/// Container and muxing overhead reserved when converting a byte target into
/// a bitrate budget.
///
/// Measured on a five-second sample: the two-pass encode overshot the
/// video-plus-audio budget by roughly 2 percent, so 3 percent keeps the
/// delivered file at or below the requested size.
pub const CONTAINER_OVERHEAD_RATIO: f64 = 0.03;

/// Below this video bitrate the encoder cannot produce a usable picture, so a
/// target that leaves less is rejected before `FFmpeg` starts.
pub const MIN_VIDEO_BITRATE_KBPS: u32 = 50;
