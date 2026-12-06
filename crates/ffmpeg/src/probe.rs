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
    /// Overall bitrate in bits per second, when the container reports one.
    pub bit_rate: Option<u64>,
    /// Size of the file in bytes, when the container reports one.
    pub size_bytes: Option<u64>,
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
    /// Profile name `ffprobe` reported, e.g. `High` or `Constrained Baseline`.
    pub profile: Option<String>,
    /// Stream bitrate in bits per second, when the stream reports one.
    pub bit_rate: Option<u64>,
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
    /// Stream bitrate in bits per second, when the stream reports one.
    pub bit_rate: Option<u64>,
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
    /// Overall bitrate in bits per second, as a decimal string.
    bit_rate: Option<String>,
    /// File size in bytes, as a decimal string.
    size: Option<String>,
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
    /// Profile name, video only.
    profile: Option<String>,
    /// Stream bitrate, as a decimal string.
    bit_rate: Option<String>,
    /// Stream duration, as a decimal string.
    duration: Option<String>,
    /// Rational average frame rate, e.g. `30000/1001`.
    avg_frame_rate: Option<String>,
    /// Rational base frame rate, used when the average is unusable.
    r_frame_rate: Option<String>,
    /// Sample rate as a decimal string, audio only.
    sample_rate: Option<String>,
    /// Channel count, audio only.
    channels: Option<u8>,
    /// Stream flags; `attached_pic` marks embedded cover art.
    disposition: Option<RawDisposition>,
}

/// The stream flags ffprobe reports.
#[derive(Debug, Deserialize)]
struct RawDisposition {
    /// 1 when the stream is cover art attached to an audio file.
    attached_pic: Option<u8>,
}

impl RawStream {
    /// Whether this stream is embedded cover art rather than real video.
    fn is_cover_art(&self) -> bool {
        self.disposition
            .as_ref()
            .and_then(|disposition| disposition.attached_pic)
            .is_some_and(|attached| attached != 0)
    }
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

    // One lookup feeds both the stream and its duration, so the "is this the
    // real video stream" rule exists in a single place.
    let video_entry = document
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("video") && !stream.is_cover_art());
    let video = video_entry.map(video_stream).transpose()?;
    let audio = document
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("audio"))
        .map(audio_stream)
        .transpose()?;

    Ok(MediaProbe {
        duration_ms: video
            .as_ref()
            .and_then(|_| {
                document
                    .streams
                    .iter()
                    .find(|stream| {
                        stream.codec_type.as_deref() == Some("video") && !stream.is_cover_art()
                    })
                    .and_then(|stream| parse_duration(stream.duration.as_deref()))
            })
            .or_else(|| {
                parse_duration(
                    document
                        .format
                        .as_ref()
                        .and_then(|format| format.duration.as_deref()),
                )
            }),
        video,
        audio,
        bit_rate: parse_u64_field(
            document
                .format
                .as_ref()
                .and_then(|format| format.bit_rate.as_deref()),
        ),
        size_bytes: parse_u64_field(
            document
                .format
                .as_ref()
                .and_then(|format| format.size.as_deref()),
        ),
    })
}

/// Parses a decimal integer field, treating anything else as absent.
fn parse_u64_field(text: Option<&str>) -> Option<u64> {
    text?.trim().parse::<u64>().ok()
}

/// Derives the colour depth from a pixel format, the way the Python tree does.
///
/// The depth only ever appears as a suffix (`yuv420p10le`) or in the `p0xx`
/// planar formats, so matching the whole tail avoids reading `nv12` as 12-bit.
#[must_use]
pub fn bit_depth(pixel_format: &str) -> u8 {
    let lower = pixel_format.to_ascii_lowercase();
    for (marker, depth) in [
        ("16le", 16),
        ("16be", 16),
        ("12le", 12),
        ("12be", 12),
        ("10le", 10),
        ("10be", 10),
    ] {
        if lower.ends_with(marker) {
            return depth;
        }
    }
    for (marker, depth) in [("p016", 16), ("p012", 12), ("p010", 10)] {
        if lower.starts_with(marker) {
            return depth;
        }
    }
    8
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
            "動画ストリームの解像度を取得できませんでした: codec={codec}"
        )));
    }
    Ok(VideoStream {
        codec,
        width,
        height,
        pixel_format: raw.pix_fmt.clone(),
        // Python reads the real rate first and only falls back to the average,
        // and the two differ on VFR files (10 vs 10.112) and on raw streams
        // (60 vs 25); `max_fps` clamps against this value.
        frame_rate: raw
            .r_frame_rate
            .as_deref()
            .and_then(parse_frame_rate)
            .or_else(|| raw.avg_frame_rate.as_deref().and_then(parse_frame_rate)),
        profile: raw.profile.clone(),
        bit_rate: parse_u64_field(raw.bit_rate.as_deref()),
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
        bit_rate: parse_u64_field(raw.bit_rate.as_deref()),
    })
}

/// Converts an ffprobe duration string (`12.345678`) to milliseconds.
///
/// ffprobe writes `N/A` for a damaged or still-growing file and can print a
/// negative value for a broken index; both mean "unknown", not "fail".
fn parse_duration(raw: Option<&str>) -> Option<u64> {
    let seconds = raw?.trim().parse::<f64>().ok()?;
    if seconds <= 0.0 {
        return None;
    }
    let duration = std::time::Duration::try_from_secs_f64(seconds).ok()?;
    u64::try_from(duration.as_millis()).ok()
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
    fn reads_the_profile_and_the_audio_bitrate() {
        const DETAIL: &str = r#"{
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 320, "height": 240,
                 "pix_fmt": "yuv420p", "profile": "Constrained Baseline"},
                {"codec_type": "audio", "codec_name": "aac", "sample_rate": "44100",
                 "channels": 1, "bit_rate": "69426"}
            ],
            "format": {"duration": "3.0"}
        }"#;
        let probe = parse_probe(DETAIL).expect("the document parses");
        let video = probe.video.expect("a video stream");
        assert_eq!(video.profile.as_deref(), Some("Constrained Baseline"));
        let audio = probe.audio.expect("an audio stream");
        assert_eq!(audio.sample_rate, Some(44_100));
        assert_eq!(audio.channels, Some(1));
        assert_eq!(audio.bit_rate, Some(69_426));
    }

    #[test]
    fn the_video_stream_duration_wins_over_the_container() {
        const MIXED: &str = r#"{
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 320, "height": 240,
                 "duration": "5.933333"}
            ],
            "format": {"duration": "6.500000"}
        }"#;
        let probe = parse_probe(MIXED).expect("the document parses");
        assert_eq!(probe.duration_ms, Some(5_933));
    }

    #[test]
    fn a_cover_art_stream_is_not_the_video() {
        const ART: &str = r#"{
            "streams": [
                {"codec_type": "video", "codec_name": "png", "width": 300, "height": 300,
                 "disposition": {"attached_pic": 1}, "duration": "9.0"},
                {"codec_type": "audio", "codec_name": "mp3", "sample_rate": "44100"}
            ],
            "format": {"duration": "3.0"}
        }"#;
        let probe = parse_probe(ART).expect("the document parses");
        assert!(probe.video.is_none(), "cover art is not a video stream");
        assert_eq!(
            probe.duration_ms,
            Some(3_000),
            "the container duration is used instead"
        );
    }

    #[test]
    fn reads_the_container_bitrate_and_size() {
        const WITH_FORMAT: &str = r#"{
            "streams": [],
            "format": {"duration": "2.5", "bit_rate": "1500000", "size": "468750"}
        }"#;
        let probe = parse_probe(WITH_FORMAT).expect("the document parses");
        assert_eq!(probe.bit_rate, Some(1_500_000));
        assert_eq!(probe.size_bytes, Some(468_750));
    }

    #[test]
    fn a_missing_or_malformed_field_is_absent() {
        const ODD: &str = r#"{
            "streams": [],
            "format": {"duration": "2.5", "bit_rate": "N/A", "size": ""}
        }"#;
        let probe = parse_probe(ODD).expect("the document parses");
        assert_eq!(probe.bit_rate, None);
        assert_eq!(probe.size_bytes, None);
    }

    #[test]
    fn the_colour_depth_comes_from_the_pixel_format() {
        assert_eq!(super::bit_depth("yuv420p"), 8);
        assert_eq!(super::bit_depth("yuv420p10le"), 10);
        assert_eq!(super::bit_depth("yuv422p12be"), 12);
        assert_eq!(super::bit_depth("nv12"), 8, "nv12 is 8-bit despite the 12");
        assert_eq!(super::bit_depth("p010le"), 10, "the planar 10-bit format");
        assert_eq!(super::bit_depth("gray"), 8);
    }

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
                audio: None,
                bit_rate: None,
                size_bytes: None,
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
    fn an_unreadable_duration_becomes_unknown() {
        for duration in ["soon", "N/A", "-1.0", "0"] {
            let json = format!(r#"{{"streams": [], "format": {{"duration": "{duration}"}}}}"#);

            let probe = parse_probe(&json).expect("the document is still readable");

            assert_eq!(
                probe.duration_ms, None,
                "duration {duration} must be unknown"
            );
        }
    }

    #[test]
    fn cover_art_is_not_treated_as_a_video_stream() {
        let json = r#"{
            "streams": [
                {"codec_type": "video", "codec_name": "mjpeg", "width": 600, "height": 600,
                 "disposition": {"attached_pic": 1}},
                {"codec_type": "audio", "codec_name": "aac", "sample_rate": "44100", "channels": 2}
            ],
            "format": {"duration": "180.0"}
        }"#;

        let probe = parse_probe(json).expect("the fixture is valid");

        assert_eq!(
            probe.video, None,
            "cover art must not become the video stream"
        );
        assert_eq!(probe.audio.expect("audio stream").codec, "aac");
    }

    #[test]
    fn a_sample_rate_that_is_not_a_number_is_reported() {
        let json =
            r#"{"streams": [{"codec_type": "audio", "codec_name": "aac", "sample_rate": "high"}]}"#;

        let error = parse_probe(json).expect_err("a non-numeric sample rate must fail");

        assert!(matches!(error, FfmpegError::Number(_)), "{error:?}");
    }

    #[test]
    fn the_base_frame_rate_is_used_when_the_average_is_unusable() {
        let json = r#"{"streams": [{"codec_type": "video", "codec_name": "h264", "width": 1280,
            "height": 720, "avg_frame_rate": "0/0", "r_frame_rate": "25/1"}]}"#;

        let probe = parse_probe(json).expect("the fixture is valid");

        assert_eq!(probe.video.and_then(|video| video.frame_rate), Some(25.0));
    }

    #[test]
    fn the_real_frame_rate_wins_over_the_average() {
        // Python reads `r_frame_rate` (analyzer._parse_fps); the average would
        // report 15.25 here and 10.112 on the VFR fixture instead of 10.
        let json = r#"{"streams": [{"codec_type": "video", "codec_name": "h264", "width": 1280,
            "height": 720, "avg_frame_rate": "900/59", "r_frame_rate": "15/1"}]}"#;

        let probe = parse_probe(json).expect("the fixture is valid");

        let rate = probe
            .video
            .and_then(|video| video.frame_rate)
            .expect("a rate");
        assert!((rate - 15.0).abs() < 0.01, "rate was {rate}");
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
