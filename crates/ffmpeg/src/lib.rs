//! `FFmpeg` and `ffprobe` integration for `AmeCompression`.
//!
//! Phase 2 of the Rust migration (#289): this crate owns everything that talks
//! to the bundled binaries. The first slice parses what they print — the
//! ffprobe document and the `-progress pipe:1` stream — so the parsing rules
//! run in the normal test suite, without spawning a process.
//!
//! This slice adds the cancellation token and the bounded stderr tail; the
//! process spawner and the command builders arrive in the next slice, and
//! `clippy.toml` already forbids `std::process::Command::new` outside this
//! crate so no other module can start `FFmpeg` by accident.

pub mod cancel;
pub mod error;
pub mod probe;
pub mod progress;
pub mod tail;

pub use cancel::CancelToken;
pub use error::FfmpegError;
pub use probe::{AudioStream, MediaProbe, VideoStream, parse_probe};
pub use progress::{ProgressParser, ProgressUpdate};
pub use tail::LogTail;
