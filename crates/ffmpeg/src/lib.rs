//! `FFmpeg` and `ffprobe` integration for `AmeCompression`.
//!
//! Phase 2 of the Rust migration (#289): this crate owns everything that talks
//! to the bundled binaries. The first slice parses what they print — the
//! ffprobe document and the `-progress pipe:1` stream — so the parsing rules
//! run in the normal test suite, without spawning a process.
//!
//! This slice adds the `ffprobe` runner, the bounded line reader it feeds and
//! the stderr tail; the streaming `ffmpeg` run loop arrives with the job runner.
//! `clippy.toml` forbids `std::process::Command::new` outside this crate, so no
//! other module can start `FFmpeg` by accident.

pub mod audio_command;
pub mod cancel;
pub mod command;
pub mod encode;
pub mod error;
pub mod partial;
pub mod probe;
pub(crate) mod process;
pub mod progress;
pub mod runner;
pub mod tail;
pub mod volume_levels;

pub use audio_command::{AudioCommand, MP3_BITRATE_MAX, MP3_BITRATE_MIN, MP3_CODEC};
pub use cancel::CancelToken;
pub use command::{AudioOptions, VideoCommand, VolumeGain, build_audio_filter, parse_volume_gain};
pub use encode::{EncodeExit, EncodeOutcome, run as run_encode};
pub use error::FfmpegError;
pub use partial::PartialOutput;
pub use probe::{AudioStream, MediaProbe, VideoStream, bit_depth, parse_probe};
pub use progress::{ProgressParser, ProgressUpdate};
pub use runner::{ProbeRunner, read_lines};
pub use tail::LogTail;
pub use volume_levels::{VolumeLevels, parse_volumedetect};
