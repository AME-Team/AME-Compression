//! Media probing for the window.
//!
//! The Flask tree exposed the same information through `backend/analyzer.py`;
//! this module is the Rust replacement so Phase 3 can stop asking the sidecar
//! for the width, height and duration it needs before enqueueing a job.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ame_ffmpeg::encode::command_from_args;
use ame_ffmpeg::probe::bit_depth;
use ame_ffmpeg::{CancelToken, ProbeRunner, VolumeLevels, parse_volumedetect, run_encode};
use serde::Serialize;

/// The parts of a probe the window uses.
#[derive(Debug, Clone, Serialize)]
pub struct ProbeView {
    /// `video` or `audio`, matching the window's `MediaInfo.type`.
    pub r#type: String,
    /// Container duration **in seconds**; `None` when the file has none.
    pub duration: Option<f64>,
    /// Width of the first video stream.
    pub width: Option<u32>,
    /// Height of the first video stream.
    pub height: Option<u32>,
    /// Average frame rate of the first video stream.
    pub fps: Option<f64>,
    /// Overall bitrate in bits per second.
    pub bit_rate: Option<u64>,
    /// Colour depth derived from the pixel format.
    pub bit_depth: Option<u8>,
    /// Pixel format of the first video stream.
    pub pix_fmt: Option<String>,
    /// Codec name of the video stream, or of the audio stream when there is none.
    pub codec_name: Option<String>,
    /// Profile of the video stream, e.g. `High`.
    pub profile: Option<String>,
    /// True when `bit_rate` was derived from the file size rather than read.
    pub bit_rate_estimated: bool,
    /// Sample rate of the first audio stream.
    pub sample_rate: Option<u32>,
    /// Channel count of the first audio stream.
    pub channels: Option<u8>,
    /// Size of the file in bytes.
    pub size_bytes: Option<u64>,
}

/// Paths this process has promised to a job but has not created yet.
fn reserved() -> &'static parking_lot::Mutex<std::collections::HashSet<PathBuf>> {
    static RESERVED: std::sync::OnceLock<parking_lot::Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::OnceLock::new();
    RESERVED.get_or_init(|| parking_lot::Mutex::new(std::collections::HashSet::new()))
}

/// Releases a name once its job no longer needs it.
///
/// The Python tree releases on job completion; without it a repeated stem would
/// keep counting up (`_2`, `_3`, ...) until the attempt limit.
pub fn release_output_path(path: &Path) {
    let _removed = reserved().lock().remove(path);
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
    let runner = ProbeRunner::new(&crate::ffmpeg::tool_command(crate::ffmpeg::FFPROBE));
    let probe = runner
        .probe(&path)
        .map_err(|error| format!("動画の情報を読み取れませんでした（{error}）。"))?;
    let video = probe.video.as_ref();
    let audio = probe.audio.as_ref();
    // Python prefers the stream's own figure, then the container's, and only
    // then estimates from the file size; the flag tells the window which.
    let bit_rate = video
        .and_then(|stream| stream.bit_rate)
        .map(|value| (Some(value), false))
        // An audio-only file has no video stream, and its own stream figure is
        // more accurate than the container's.
        .or_else(|| {
            audio
                .and_then(|stream| stream.bit_rate)
                .map(|value| (Some(value), false))
        })
        .or_else(|| probe.bit_rate.map(|value| (Some(value), true)))
        .unwrap_or_else(|| {
            let size = probe.size_bytes;
            let duration_secs = probe
                .duration_ms
                .map(|millis| Duration::from_millis(millis).as_secs_f64());
            match (size, duration_secs) {
                (Some(bytes), Some(seconds)) if seconds > 0.0 => {
                    let bits = bytes.saturating_mul(8);
                    let rate = bits
                        .to_string()
                        .parse::<f64>()
                        .map_or(0.0, |value| value / seconds);
                    (
                        Some(rate.round().to_string().parse::<u64>().unwrap_or(0)),
                        true,
                    )
                }
                _ => (None, false),
            }
        });
    Ok(ProbeView {
        r#type: if video.is_some() { "video" } else { "audio" }.to_owned(),
        // The window works in seconds; handing it milliseconds would make the
        // target-size bitrate a thousand times too small.
        // A missing duration must stay missing: it is the denominator of the
        // target-size bitrate, so `0` would silently produce nonsense.
        duration: probe
            .duration_ms
            .map(|millis| Duration::from_millis(millis).as_secs_f64()),
        width: video.map(|stream| stream.width),
        height: video.map(|stream| stream.height),
        fps: video.and_then(|stream| stream.frame_rate),
        bit_rate: bit_rate.0,
        bit_rate_estimated: bit_rate.1,
        bit_depth: video.and_then(|stream| stream.pixel_format.as_deref().map(bit_depth)),
        pix_fmt: video.and_then(|stream| stream.pixel_format.clone()),
        codec_name: video
            .map(|stream| stream.codec.clone())
            .or_else(|| audio.map(|stream| stream.codec.clone())),
        profile: video.and_then(|stream| stream.profile.clone()),
        sample_rate: audio.and_then(|stream| stream.sample_rate),
        channels: audio.and_then(|stream| stream.channels),
        size_bytes: probe.size_bytes,
    })
}

/// Returns where an encode should write, next to the input file.
///
/// # Errors
///
/// Returns a user-facing message when the container is not `mp4` or `mkv`.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn output_path_for(input: String, container: String) -> Result<String, String> {
    if container != "mp4" && container != "mkv" {
        return Err(format!(
            "出力コンテナは mp4 か mkv を指定してください（{container} は未対応です）。"
        ));
    }
    // Paths handed out in this process are reserved as well: two inputs that
    // share a stem would otherwise both pick `clip_compressed.mkv` before
    // either file exists, and the second job would overwrite the first.
    let path = ame_core::output::default_output_path(Path::new(&input), &container, |candidate| {
        candidate.exists() || reserved().lock().contains(candidate)
    })
    .ok_or_else(|| {
        "出力ファイル名を決められませんでした。同じ名前のファイルが多すぎます。".to_owned()
    })?;
    let _inserted = reserved().lock().insert(path.clone());
    Ok(path.to_string_lossy().into_owned())
}

/// Volume analysis result for the window.
#[derive(Debug, Clone, Serialize)]
pub struct VolumeView {
    /// Mean level in dB.
    pub mean_db: f64,
    /// Peak level in dB.
    pub max_db: f64,
    /// Gain that reaches the target without clipping.
    pub recommended_gain: f64,
}

/// Measures a file's levels with `volumedetect`.
///
/// Both the analysis command and the automatic volume gain go through this
/// function, so the number the window shows and the number applied to an
/// encode cannot drift apart.
#[must_use]
pub(crate) fn measure_levels(input: &Path) -> Option<VolumeLevels> {
    let args: Vec<std::ffi::OsString> = vec![
        std::ffi::OsString::from(crate::ffmpeg::tool_command(crate::ffmpeg::FFMPEG)),
        std::ffi::OsString::from("-i"),
        input.as_os_str().to_owned(),
        std::ffi::OsString::from("-vn"),
        std::ffi::OsString::from("-sn"),
        std::ffi::OsString::from("-dn"),
        std::ffi::OsString::from("-af"),
        std::ffi::OsString::from("volumedetect"),
        std::ffi::OsString::from("-f"),
        std::ffi::OsString::from("null"),
        std::ffi::OsString::from("-"),
    ];
    let process = command_from_args(&args)?;
    let cancel = CancelToken::new();
    let outcome = run_encode(process, &cancel, &mut |_update| {}).ok()?;
    parse_volumedetect(&outcome.log.joined())
}

/// Measures a file's level with `volumedetect`.
///
/// # Errors
///
/// Returns a user-facing message when `FFmpeg` cannot run or does not report
/// both levels.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn analyze_volume(path: String) -> Result<VolumeView, String> {
    let levels = measure_levels(Path::new(&path))
        .ok_or_else(|| "音量を解析できませんでした（測定値が出力されませんでした）。".to_owned())?;
    Ok(VolumeView {
        mean_db: levels.mean_db,
        max_db: levels.max_db,
        recommended_gain: ame_core::volume::recommended_gain(levels.mean_db, levels.max_db),
    })
}
