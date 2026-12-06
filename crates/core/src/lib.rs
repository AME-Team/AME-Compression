//! UI-independent compression logic for `AmeCompression`.
//!
//! This crate holds the rules that turn a compression request into an `FFmpeg`
//! invocation: bitrate parsing, output resolution and the two-pass
//! target-size budget. It performs no I/O, so every rule can be tested without
//! `FFmpeg` and reused unchanged by the Tauri command layer.
//!
//! The modules mirror their Python counterparts in `backend/` until the
//! migration finishes; keep both in sync while the Python backend is still
//! shipped.

pub mod analysis;
pub mod bitrate;
pub mod config;
pub mod output;
pub mod quality;
pub mod resolution;
pub mod shell;
pub mod target;
pub mod volume;
