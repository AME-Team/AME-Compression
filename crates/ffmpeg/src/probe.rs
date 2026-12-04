//! Parses the JSON that `ffprobe -print_format json -show_format -show_streams`
//! writes to stdout.
//!
//! Only the fields the analyser needs are kept: the duration, the first video
//! stream and the first audio stream. Everything else in the ffprobe document
//! is ignored, so a future ffprobe release can add fields without breaking the
//! parser.

use serde::Deserialize;

use crate::error::FfmpegError;

/// Media information the analyser and the file picker need.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaProbe {
    /// Container duration in milliseconds, when the format section has one.
    pub duration_ms: Option<u64>,
    /// First video stream, when the file has one.
    pub video: Option<VideoStream>,
    /// First audio stream, when the file has one.
    pub audio: Option<AudioStream>,
}

/// First video stream of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoStream {
    /// Codec name ffprobe reported, e.g. `h264`.
    pub codec: String,
    /// Coded width in pixels.
    pub width: u32,
    /// Coded height in pixels.
    pub height: u32,
    /// Pixel format, e.g. `yuv420p10le`.
    pub pixel_format: Option<String>,
    /// Average frame rate in frames per second, when the stream reports one.
    pub frame_rate: Option<f64>,
}

/// First audio stream of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioStream {
    /// Codec name ffprobe reported, e.g. `aac`.
    pub codec: String,
    /// Sample rate in hertz.
    pub sample_rate: Option<u32>,
    /// Channel count.
    pub channels: Option<u8>,
}

/// The parts of the ffprobe document this crate reads.
#[derive(Debug, Deserialize)]
struct Document {
    /// Every stream in the file, in ffprobe order.
    #[serde(default)]
    streams: Vec<RawStream>,
    /// Container level metadata.
    format: Option<RawFormat>,
}

/// Container level metadata.
#[derive(Debug, Deserialize)]
struct RawFormat {
    /// Duration in seconds, as a decimal string.
    duration: Option<String>,
}

/// One stream entry as ffprobe writes it.
#[derive(Debug, Deserialize)]
struct RawStream {
    /// `video`, `audio`, `subtitle`, ...
    codec_type: Option<String>,
    /// Codec name, e.g. `hevc`.
    codec_name: Option<String>,
    /// Coded width, video only.
    width: Option<u32>,
    /// Coded height, video only.
    height: Option<u32>,
    /// Pixel format, video only.
    pix_fmt: Option<String>,
    /// Rational average frame rate, e.g. `30000/1001`.
    avg_frame_rate: Option<String>,
    /// Sample rate as a decimal string, audio only.
    sample_rate: Option<String>,
    /// Channel count, audio only.
    channels: Option<u8>,
}

/// Parses the ffprobe document.
///
/// # Errors
///
/// Returns [`FfmpegError::Probe`] when the document is not valid JSON or a
/// video stream reports a zero dimension, and [`FfmpegError::Number`] when a
/// duration, sample rate or frame rate is not a number.
pub fn parse_probe(json: &str) -> Result<MediaProbe, FfmpegError> {
    let document: Document =
        serde_json::from_str(json).map_err(|error| FfmpegError::Probe(error.to_string()))?;

    let video = document
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("video"))
        .map(video_stream)
        .transpose()?;
    let audio = document
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("audio"))
        .map(audio_stream)
        .transpose()?;

    Ok(MediaProbe {
        duration_ms: parse_duration(
            document
                .format
                .as_ref()
                .and_then(|format| format.duration.as_deref()),
        )?,
        video,
        audio,
    })
}

/// Builds the video stream, rejecting a stream without a usable size.
fn video_stream(raw: &RawStream) -> Result<VideoStream, FfmpegError> {
    let codec = raw
        .codec_name
        .clone()
        .unwrap_or_else(|| "unknown".to_owned());
    let width = raw.width.unwrap_or(0_u32);
    let height = raw.height.unwrap_or(0_u32);
    if width == 0 || height == 0 {
        return Err(FfmpegError::Probe(format!(
            "動画ストリームの解像度を取得できませんでした（codec={codec}）"
        )));
    }
    Ok(VideoStream {
        codec,
        width,
        height,
        pixel_format: raw.pix_fmt.clone(),
        frame_rate: raw.avg_frame_rate.as_deref().and_then(parse_frame_rate),
    })
}

/// Builds the audio stream.
fn audio_stream(raw: &RawStream) -> Result<AudioStream, FfmpegError> {
    let codec = raw
        .codec_name
        .clone()
        .unwrap_or_else(|| "unknown".to_owned());
    let sample_rate = match raw.sample_rate.as_deref() {
        None => None,
        Some(text) => Some(
            text.parse::<u32>()
                .map_err(|_error| FfmpegError::Number(format!("sample_rate={text}")))?,
        ),
    };
    Ok(AudioStream {
        codec,
        sample_rate,
        channels: raw.channels,
    })
}

/// Converts an ffprobe duration string (`12.345678`) to milliseconds.
fn parse_duration(raw: Option<&str>) -> Result<Option<u64>, FfmpegError> {
    let Some(text) = raw else { return Ok(None) };
    let seconds = text
        .parse::<f64>()
        .map_err(|_error| FfmpegError::Number(format!("duration={text}")))?;
    let duration = std::time::Duration::try_from_secs_f64(seconds)
        .map_err(|_error| FfmpegError::Number(format!("duration={text}")))?;
    let millis = u64::try_from(duration.as_millis())
        .map_err(|_error| FfmpegError::Number(format!("duration={text}")))?;
    Ok(Some(millis))
}

/// Converts a rational frame rate (`30000/1001`) to frames per second.
fn parse_frame_rate(raw: &str) -> Option<f64> {
    let (numerator_text, denominator_text) = raw.split_once('/')?;
    let numerator = numerator_text.parse::<f64>().ok()?;
    let denominator = denominator_text.parse::<f64>().ok()?;
    if numerator <= 0.0 || denominator <= 0.0 {
        return None;
    }
    Some(numerator / denominator)
}

#[cfg(test)]
mod tests {
    use super::{MediaProbe, parse_probe};
    use crate::error::FfmpegError;

    const TYPICAL: &str = r#"{
        "streams": [
            {"codec_type": "video", "codec_name": "hevc", "width": 3840, "height": 2160,
             "pix_fmt": "yuv420p10le", "avg_frame_rate": "30000/1001"},
            {"codec_type": "audio", "codec_name": "aac", "sample_rate": "48000", "channels": 2}
        ],
        "format": {"duration": "12.345678"}
    }"#;

    #[test]
    fn reads_the_first_video_and_audio_stream() {
        let probe = parse_probe(TYPICAL).expect("the fixture is valid");

        assert_eq!(probe.duration_ms, Some(12_345));
        let video = probe.video.expect("the fixture has a video stream");
        assert_eq!(video.codec, "hevc");
        assert_eq!(video.width, 3840);
        assert_eq!(video.height, 2160);
        assert_eq!(video.pixel_format.as_deref(), Some("yuv420p10le"));
        let rate = video.frame_rate.expect("the fixture has a frame rate");
        assert!((rate - 29.97).abs() < 0.01, "frame rate was {rate}");
        let audio = probe.audio.expect("the fixture has an audio stream");
        assert_eq!(audio.codec, "aac");
        assert_eq!(audio.sample_rate, Some(48_000));
        assert_eq!(audio.channels, Some(2));
    }

    #[test]
    fn an_audio_only_file_has_no_video_stream() {
        let json = r#"{"streams": [{"codec_type": "audio", "codec_name": "mp3"}], "format": {"duration": "3.5"}}"#;

        let probe = parse_probe(json).expect("the fixture is valid");

        assert_eq!(probe.video, None);
        assert_eq!(probe.audio.expect("audio stream").codec, "mp3");
        assert_eq!(probe.duration_ms, Some(3_500));
    }

    #[test]
    fn a_document_without_a_format_section_has_no_duration() {
        let json = r#"{"streams": []}"#;

        let probe = parse_probe(json).expect("the fixture is valid");

        assert_eq!(
            probe,
            MediaProbe {
                duration_ms: None,
                video: None,
                audio: None
            }
        );
    }

    #[test]
    fn a_video_stream_without_dimensions_is_rejected() {
        let json = r#"{"streams": [{"codec_type": "video", "codec_name": "h264", "width": 0, "height": 1080}]}"#;

        let error = parse_probe(json).expect_err("a zero width must be rejected");

        assert!(matches!(error, FfmpegError::Probe(_)), "{error:?}");
        assert!(error.to_string().contains("解像度"), "{error}");
    }

    #[test]
    fn invalid_json_is_reported_as_a_probe_error() {
        let error = parse_probe("{not json").expect_err("broken JSON must fail");

        assert!(matches!(error, FfmpegError::Probe(_)), "{error:?}");
    }

    #[test]
    fn a_duration_that_is_not_a_number_is_reported() {
        let json = r#"{"streams": [], "format": {"duration": "soon"}}"#;

        let error = parse_probe(json).expect_err("a non-numeric duration must fail");

        assert!(matches!(error, FfmpegError::Number(_)), "{error:?}");
    }

    #[test]
    fn a_sample_rate_that_is_not_a_number_is_reported() {
        let json =
            r#"{"streams": [{"codec_type": "audio", "codec_name": "aac", "sample_rate": "high"}]}"#;

        let error = parse_probe(json).expect_err("a non-numeric sample rate must fail");

        assert!(matches!(error, FfmpegError::Number(_)), "{error:?}");
    }

    #[test]
    fn an_unusable_frame_rate_is_dropped_instead_of_failing() {
        for rate in ["0/0", "30000/0", "not-a-rate", "-1/1"] {
            let json = format!(
                r#"{{"streams": [{{"codec_type": "video", "codec_name": "h264", "width": 1280, "height": 720, "avg_frame_rate": "{rate}"}}]}}"#
            );
            let probe = parse_probe(&json).expect("the fixture is valid");
            assert_eq!(
                probe.video.and_then(|video| video.frame_rate),
                None,
                "rate {rate} must be dropped"
            );
        }
    }
}
