//! Media probing for the window.
//!
//! The Flask tree exposed the same information through `backend/analyzer.py`;
//! this module is the Rust replacement so Phase 3 can stop asking the sidecar
//! for the width, height and duration it needs before enqueueing a job.

use ame_ffmpeg::ProbeRunner;
use serde::Serialize;

/// The parts of a probe the window uses.
#[derive(Debug, Clone, Serialize)]
pub struct ProbeView {
    /// Container duration in milliseconds, when it could be read.
    pub duration_ms: Option<u64>,
    /// Width of the first video stream.
    pub width: Option<u32>,
    /// Height of the first video stream.
    pub height: Option<u32>,
    /// Codec of the first video stream, e.g. `h264`.
    pub video_codec: Option<String>,
    /// Codec of the first audio stream, e.g. `aac`.
    pub audio_codec: Option<String>,
}

/// Probes a file with `ffprobe` and returns what the window needs.
///
/// # Errors
///
/// Returns a user-facing message when `ffprobe` cannot start, times out, or
/// reports something that cannot be parsed.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn probe_media(path: String) -> Result<ProbeView, String> {
    let runner = ProbeRunner::new("ffprobe");
    let probe = runner
        .probe(&path)
        .map_err(|error| format!("動画の情報を読み取れませんでした（{error}）。"))?;
    let video = probe.video.as_ref();
    Ok(ProbeView {
        duration_ms: probe.duration_ms,
        width: video.map(|stream| stream.width),
        height: video.map(|stream| stream.height),
        video_codec: video.map(|stream| stream.codec.clone()),
        audio_codec: probe.audio.as_ref().map(|stream| stream.codec.clone()),
    })
}
