//! Compression-settings analysis for the window.
//!
//! Ports `backend/analyzer.py`'s two entry points. The JSON keys and the
//! wording match the Python tree because the window reads them directly.

use std::path::{Path, PathBuf};

use ame_core::analysis::{audio_reason, quality_reason, recommended_mp3_bitrate};
use ame_core::quality::{
    DEFAULT_CRF, DEFAULT_DENOISE_LEVEL, bits_per_pixel, recommend_denoise, recommended_crf,
};
use ame_ffmpeg::{MediaProbe, ProbeRunner};
use serde::Serialize;
use serde_json::{Value, json};

/// What the window gets back from a video analysis.
#[derive(Debug, Serialize)]
pub struct QualityView {
    /// Always `video`; the window branches on this before applying a CRF.
    pub media_type: String,
    /// `success` or `error`.
    pub status: String,
    /// Suggested CRF.
    pub recommended_crf: u8,
    /// Whether denoising is worth it.
    pub recommend_denoise: bool,
    /// Denoise strength, when recommended.
    pub denoise_level: Option<f32>,
    /// Gain from the volume measurement, when it could be taken.
    pub recommended_volume_gain: Option<f64>,
    /// Bits per pixel of the source.
    pub bpp: f64,
    /// Explanation shown to the user.
    pub reason: String,
    /// Probe values the window displays.
    pub metadata: Value,
}

/// What the window gets back from an audio analysis.
#[derive(Debug, Serialize)]
pub struct AudioQualityView {
    /// Always `audio`; the window branches on this before applying a bitrate.
    pub media_type: String,
    /// `success` or `error`.
    pub status: String,
    /// MP3 bitrate to use, in kbps.
    pub recommended_bitrate: u32,
    /// Bitrate the source was encoded at, in kbps.
    pub source_bitrate_kbps: Option<u32>,
    /// Always `None`: audio has no CRF.
    pub recommended_crf: Option<u8>,
    /// Always `None`: audio has no denoise advice.
    pub recommend_denoise: Option<bool>,
    /// Always `None`.
    pub denoise_level: Option<f32>,
    /// Gain from the volume measurement, when it could be taken.
    pub recommended_volume_gain: Option<f64>,
    /// Always `None`: audio has no bits-per-pixel.
    pub bpp: Option<f64>,
    /// Explanation shown to the user.
    pub reason: String,
    /// Probe values the window displays.
    pub metadata: Value,
}

/// Probes a file with `ffprobe`.
fn probe(path: &Path) -> Result<MediaProbe, String> {
    let text = path
        .to_str()
        .ok_or_else(|| "ファイルのパスを読み取れませんでした。".to_owned())?;
    ProbeRunner::new(&crate::ffmpeg::tool_command(crate::ffmpeg::FFPROBE))
        .probe(text)
        .map_err(|error| format!("ファイルの情報を読み取れませんでした（{error}）。"))
}

/// Rounds to four decimals, the precision Python reports `bpp` at.
fn round_to_four(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

/// Bitrate the panel should show: stream, then container, then size over time.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bitrates and durations stay far inside the exact range of f64"
)]
fn bit_rate_for(stream: Option<u64>, probe: &MediaProbe) -> Option<u64> {
    stream.or(probe.bit_rate).or_else(|| {
        let seconds = probe.duration_ms? as f64 / 1000.0;
        if seconds <= 0.0 {
            return None;
        }
        let bytes = probe.size_bytes? as f64;
        Some((bytes * 8.0 / seconds) as u64)
    })
}

/// Metadata for a video, keyed as Python keys it.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "durations stay far below the 2^52 where f64 is still exact"
)]
fn video_metadata(probe: &MediaProbe) -> Value {
    let video = probe.video.as_ref();
    json!({
        "width": video.map(|stream| stream.width),
        "height": video.map(|stream| stream.height),
        "fps": video.and_then(|stream| stream.frame_rate),
        "duration": probe.duration_ms.map(|ms| ms as f64 / 1000.0),
        "bit_rate": bit_rate_for(video.and_then(|stream| stream.bit_rate), probe),
        "codec_name": video.map(|stream| stream.codec.clone()),
    })
}

/// Metadata for an audio file, keyed as Python keys it.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "durations stay far below the 2^52 where f64 is still exact"
)]
fn audio_metadata(probe: &MediaProbe) -> Value {
    let audio = probe.audio.as_ref();
    json!({
        "codec_name": audio.map(|stream| stream.codec.clone()),
        "sample_rate": audio.and_then(|stream| stream.sample_rate),
        "channels": audio.and_then(|stream| stream.channels),
        "duration": probe.duration_ms.map(|ms| ms as f64 / 1000.0),
        "bit_rate": bit_rate_for(audio.and_then(|stream| stream.bit_rate), probe),
    })
}

/// Recommends compression settings for a video.
///
/// # Errors
///
/// Only probe failures are errors; a file without useful metadata comes back
/// with `status: "error"` and the default CRF, as in Python.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn analyze_quality(path: String) -> Result<QualityView, String> {
    let file = PathBuf::from(&path);
    let probe = probe(&file)?;
    let metadata = video_metadata(&probe);
    let Some(video) = probe.video.as_ref() else {
        return Ok(QualityView {
            media_type: "video".to_owned(),
            status: "error".to_owned(),
            recommended_crf: DEFAULT_CRF,
            recommend_denoise: false,
            denoise_level: None,
            recommended_volume_gain: None,
            bpp: 0.0,
            reason: "Could not extract video metadata.".to_owned(),
            metadata,
        });
    };
    let Some(bit_rate) = video.bit_rate else {
        return Ok(QualityView {
            media_type: "video".to_owned(),
            status: "success".to_owned(),
            recommended_crf: DEFAULT_CRF,
            recommend_denoise: false,
            denoise_level: None,
            recommended_volume_gain: None,
            bpp: 0.0,
            reason: "Bitrate information unavailable; using default CRF.".to_owned(),
            metadata,
        });
    };
    let fps = video.frame_rate.unwrap_or(30.0);
    let bpp = bits_per_pixel(video.width, video.height, fps, bit_rate);
    let crf = recommended_crf(bpp);
    let denoise = recommend_denoise(bpp);
    Ok(QualityView {
        media_type: "video".to_owned(),
        status: "success".to_owned(),
        recommended_crf: crf,
        recommend_denoise: denoise,
        denoise_level: denoise.then_some(DEFAULT_DENOISE_LEVEL),
        recommended_volume_gain: crate::probe::measure_levels(&file)
            .map(|levels| ame_core::volume::recommended_gain(levels.mean_db, levels.max_db)),
        bpp: round_to_four(bpp),
        reason: quality_reason(video.width, video.height, bit_rate, bpp, crf),
        metadata,
    })
}

/// Truncates a bitrate to whole kilobits, the way Python's `//` does.
fn whole_kilobits(bit_rate: u64) -> u32 {
    #[expect(
        clippy::integer_division,
        reason = "Python floors the source bitrate to whole kbps"
    )]
    let kbps = bit_rate / 1000;
    u32::try_from(kbps).unwrap_or(u32::MAX)
}

/// Recommends an MP3 bitrate for an audio file.
///
/// # Errors
///
/// Only probe failures are errors; a file without an audio stream comes back
/// with `status: "error"`, as in Python.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn analyze_audio_quality(path: String) -> Result<AudioQualityView, String> {
    let file = PathBuf::from(&path);
    let probe = probe(&file)?;
    let metadata = audio_metadata(&probe);
    let Some(audio) = probe.audio.as_ref() else {
        return Ok(AudioQualityView {
            media_type: "audio".to_owned(),
            status: "error".to_owned(),
            recommended_bitrate: 192,
            source_bitrate_kbps: None,
            recommended_crf: None,
            recommend_denoise: None,
            denoise_level: None,
            recommended_volume_gain: None,
            bpp: None,
            reason: "No audio stream found.".to_owned(),
            metadata,
        });
    };
    let Some(bit_rate) = audio.bit_rate else {
        return Ok(AudioQualityView {
            media_type: "audio".to_owned(),
            status: "success".to_owned(),
            recommended_bitrate: 192,
            source_bitrate_kbps: None,
            recommended_crf: None,
            recommend_denoise: None,
            denoise_level: None,
            recommended_volume_gain: None,
            bpp: None,
            reason: "Bitrate information unavailable; using default 192 kbps.".to_owned(),
            metadata,
        });
    };
    let source_kbps = whole_kilobits(bit_rate);
    let recommended = recommended_mp3_bitrate(source_kbps);
    Ok(AudioQualityView {
        media_type: "audio".to_owned(),
        status: "success".to_owned(),
        recommended_bitrate: recommended,
        source_bitrate_kbps: Some(source_kbps),
        recommended_crf: None,
        recommend_denoise: None,
        denoise_level: None,
        recommended_volume_gain: crate::probe::measure_levels(&file)
            .map(|levels| ame_core::volume::recommended_gain(levels.mean_db, levels.max_db)),
        bpp: None,
        reason: audio_reason(&audio.codec, source_kbps, recommended),
        metadata,
    })
}
