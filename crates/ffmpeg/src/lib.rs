//! `FFmpeg` and `ffprobe` integration for `AmeCompression`.
//!
//! Phase 2 of the Rust migration (#289): this crate owns everything that talks
//! to the bundled binaries. The first slice parses what they print — the
//! ffprobe document and the `-progress pipe:1` stream — so the parsing rules
//! run in the normal test suite, without spawning a process.
//!
//! Spawning, cancellation and the command snapshots arrive in the next slice;
//! `clippy.toml` already forbids `std::process::Command::new` outside this
//! crate so no other module can start `FFmpeg` by accident.

pub mod error;
pub mod probe;
pub mod progress;

pub use error::FfmpegError;
pub use probe::{AudioStream, MediaProbe, VideoStream, parse_probe};
pub use progress::{ProgressParser, ProgressUpdate};
