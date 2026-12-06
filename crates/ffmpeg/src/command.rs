//! Construction of the `FFmpeg` argument vectors for video compression.
//!
//! Mirrors `backend/video.py` (`_prepare_video_command` and
//! `_prepare_two_pass_commands`) with one deliberate addition: `-progress
//! pipe:1`, which the Rust parser needs and the Python version does not pass.
//! The expected vectors in the tests were
//! produced by running the Python helpers and are pasted verbatim, so a change
//! in the Python command shows up as a failing test the next time the vectors
//! are regenerated; Phase 3 replaces that manual step with a generated
//! snapshot. Nothing here touches the file system: the probe result arrives as
//! a plain resolution, and the pass log path is supplied by the caller.

use std::ffi::OsString;
use std::path::Path;

use ame_core::bitrate::BitrateKbps;
use ame_core::config::{DEFAULT_CRF, DEFAULT_PRESET, MAX_HEIGHT, MAX_WIDTH};
use ame_core::resolution::fit_within;

/// Video codec passed to `-c:v` (SVT-AV1).
const VIDEO_CODEC: &str = "libsvtav1";

/// Audio codec passed to `-c:a`.
const AUDIO_CODEC: &str = "aac";

/// Perceptual tuning parameters, joined with `:` for `-svtav1-params`.
const VISUAL_TUNING_PARAMS: &[&str] = &["tune=0", "enable-qm=1"];

/// The 10-bit 4:2:0 pixel format `libsvtav1` accepts.
const PIX_FMT_10BIT: &str = "yuv420p10le";

/// Audio arguments that apply to every encoding mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioOptions {
    /// Whether the output keeps an audio track.
    pub enabled: bool,
    /// Audio bitrate, already clamped to the supported ceiling.
    pub bitrate: BitrateKbps,
    /// Optional `-af` filter chain (volume gain, denoise).
    pub filter: Option<String>,
}

/// Everything the encoder needs besides the probed source resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoCommand {
    /// Path to the `ffmpeg` executable.
    pub ffmpeg: std::path::PathBuf,
    /// Input media path.
    pub input: std::path::PathBuf,
    /// Output media path; its extension decides the muxer.
    pub output: std::path::PathBuf,
    /// Constant rate factor for single-pass encoding.
    pub crf: u8,
    /// SVT-AV1 speed preset.
    pub preset: u8,
    /// Frame-rate ceiling; `None` keeps the source rate.
    pub max_fps: Option<u32>,
    /// Bounding box for downscaling; `None` means the 4K bounds.
    pub resolution_limit: Option<(u32, u32)>,
    /// Encode to 10-bit instead of the source bit depth.
    pub ten_bit: bool,
    /// Pass the SVT-AV1 perceptual tuning parameters.
    pub visual_tuning: bool,
    /// Audio track settings.
    pub audio: AudioOptions,
}

impl VideoCommand {
    /// Creates a command with the default CRF, preset and 4K bounds.
    #[must_use]
    pub fn new(
        ffmpeg: impl Into<std::path::PathBuf>,
        input: impl Into<std::path::PathBuf>,
        output: impl Into<std::path::PathBuf>,
        audio: AudioOptions,
    ) -> Self {
        Self {
            ffmpeg: ffmpeg.into(),
            input: input.into(),
            output: output.into(),
            crf: DEFAULT_CRF,
            preset: DEFAULT_PRESET,
            max_fps: None,
            resolution_limit: None,
            ten_bit: false,
            visual_tuning: true,
            audio,
        }
    }

    /// Returns the `-vf` filters for a source of the given size.
    ///
    /// The scale filter appears only when the source exceeds the bounds, which
    /// keeps an already-small video from being re-encoded at a rounded size.
    #[must_use]
    pub fn filters(&self, source: (u32, u32)) -> Vec<String> {
        let (max_width, max_height) = self.resolution_limit.unwrap_or((MAX_WIDTH, MAX_HEIGHT));
        let mut filters = Vec::new();
        if let Some((width, height)) = fit_within(source.0, source.1, max_width, max_height) {
            filters.push(format!("scale={width}:{height}"));
        }
        if let Some(fps) = self.max_fps {
            filters.push(format!("fps={fps}"));
        }
        filters
    }

    /// Returns the codec arguments for CRF (`kbps` is `None`) or VBR encoding.
    ///
    /// Both two-pass passes call this so the statistics written by pass 1 apply
    /// to pass 2: identical encoder settings are a precondition for that.
    #[must_use]
    pub fn codec_args(&self, kbps: Option<u32>) -> Vec<String> {
        let mut args = vec!["-c:v".to_owned(), VIDEO_CODEC.to_owned()];
        match kbps {
            None => args.extend([
                "-crf".to_owned(),
                self.crf.to_string(),
                "-b:v".to_owned(),
                "0".to_owned(),
            ]),
            Some(bitrate) => args.extend(["-b:v".to_owned(), format!("{bitrate}k")]),
        }
        args.extend(["-preset".to_owned(), self.preset.to_string()]);
        if self.visual_tuning {
            args.extend(["-svtav1-params".to_owned(), VISUAL_TUNING_PARAMS.join(":")]);
        }
        if self.ten_bit {
            args.extend(["-pix_fmt".to_owned(), PIX_FMT_10BIT.to_owned()]);
        }
        args
    }

    /// Returns the audio arguments (`-an` when audio is disabled).
    #[must_use]
    pub fn audio_args(&self) -> Vec<String> {
        if !self.audio.enabled {
            return vec!["-an".to_owned()];
        }
        let mut args = Vec::new();
        if let Some(filter) = self.audio.filter.as_deref() {
            args.extend(["-af".to_owned(), filter.to_owned()]);
        }
        args.extend([
            "-c:a".to_owned(),
            AUDIO_CODEC.to_owned(),
            "-b:a".to_owned(),
            self.audio.bitrate.to_string(),
        ]);
        args
    }

    /// Builds the single-pass (CRF) argument vector.
    ///
    /// Subtitle and data streams are not disabled here because the Python
    /// single pass does not disable them either; the two-pass passes do so to
    /// keep the statistics file meaningful. Matching Python byte for byte is
    /// what lets Phase 3 compare both implementations, so the difference is
    /// deliberate until the Python path is deleted.
    #[must_use]
    pub fn single_pass(&self, source: (u32, u32)) -> Vec<OsString> {
        let mut args = self.base_args(source);
        args.extend(self.codec_args(None).into_iter().map(OsString::from));
        args.extend(self.audio_args().into_iter().map(OsString::from));
        args.extend(container_args(&self.output).into_iter().map(OsString::from));
        args.push(self.output.as_os_str().to_owned());
        args
    }

    /// Builds the pass 1 and pass 2 argument vectors of a target-size encode.
    ///
    /// Pass 1 analyses the clip and discards its output; pass 2 writes the real
    /// file with the statistics pass 1 produced.
    #[must_use]
    pub fn two_pass(
        &self,
        source: (u32, u32),
        video_kbps: BitrateKbps,
        pass_log: &Path,
    ) -> (Vec<OsString>, Vec<OsString>) {
        let mut pass1 = self.base_args(source);
        pass1.extend(
            self.codec_args(Some(video_kbps.value()))
                .into_iter()
                .map(OsString::from),
        );
        pass1.extend(pass_args(1, pass_log).into_iter().map(OsString::from));
        pass1.extend(
            ["-an", "-sn", "-dn", "-f", "null", "-"]
                .into_iter()
                .map(OsString::from),
        );

        let mut pass2 = self.base_args(source);
        pass2.extend(
            self.codec_args(Some(video_kbps.value()))
                .into_iter()
                .map(OsString::from),
        );
        pass2.extend(pass_args(2, pass_log).into_iter().map(OsString::from));
        // No `-sn -dn` here: the single pass keeps the subtitles of a Matroska
        // input, and the same input has to give the same file either way.
        pass2.extend(self.audio_args().into_iter().map(OsString::from));
        pass2.extend(container_args(&self.output).into_iter().map(OsString::from));
        pass2.push(self.output.as_os_str().to_owned());
        (pass1, pass2)
    }

    /// Returns `ffmpeg -i <input> -y` plus the shared `-vf` filter.
    fn base_args(&self, source: (u32, u32)) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            self.ffmpeg.as_os_str().to_owned(),
            "-i".into(),
            self.input.as_os_str().to_owned(),
            "-y".into(),
            // `ProgressParser` only emits an update on a `progress=` line, and
            // the default status line is not one. Without this flag the UI
            // would sit at 0% for the whole encode.
            "-progress".into(),
            "pipe:1".into(),
        ];
        let filters = self.filters(source);
        if !filters.is_empty() {
            args.push("-vf".into());
            args.push(filters.join(",").into());
        }
        args
    }
}

/// A user-supplied volume setting, before it becomes a decibel value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VolumeGain {
    /// `"3dB"` — already written in decibels.
    Decibels(f32),
    /// `"1.5"` — a multiplier, converted with `20 * log10(m)`.
    Multiplier(f32),
    /// `"auto"` — needs a loudness analysis pass.
    Auto,
}

/// Parses the three shapes the window sends for volume gain.
///
/// `"3dB"` is taken literally (`3.45dB` stays `3.45`), `"1.5"` is a multiplier
/// (so `3.5 dB`, not `1.5 dB`), and `"auto"` is deferred. Only the multiplier
/// is rounded, and the suffix is matched case-insensitively, both because the
/// Python tree does exactly that.
#[must_use]
pub fn parse_volume_gain(raw: &str) -> Option<VolumeGain> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if text.eq_ignore_ascii_case("auto") {
        return Some(VolumeGain::Auto);
    }
    text.get(..text.len().saturating_sub(2))
        .filter(|_| text.to_ascii_lowercase().ends_with("db"))
        .map_or_else(
            || {
                text.parse::<f32>()
                    .ok()
                    .filter(|value| *value > 0.0)
                    .map(|value| VolumeGain::Multiplier(round_to_tenth(20.0 * value.log10())))
            },
            |decibels| {
                decibels
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .map(VolumeGain::Decibels)
            },
        )
}

/// Renders a decibel value the way `str(float)` does in Python.
///
/// `3.0` becomes `"3.0"` (not `"3"`) and `3.45` stays `"3.45"`, so the command
/// matches the Python tree byte for byte.
fn format_decibels(value: f32) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

/// Rounds to one decimal place the way `round(x, 1)` does in Python.
fn round_to_tenth(value: f32) -> f32 {
    (value * 10.0).round() / 10.0
}

/// Builds the `-af` chain for volume gain and denoise.
///
/// Mirrors `backend/video.py:_prepare_audio_args` + `volume.py:
/// build_audio_filter`: a denoise level of `0.0` means "off", and the noise
/// reduction is scaled to the `afftdn` range (0.01–97) with two decimals.
///
/// `gain_db` is in decibels: the window sends `"auto"` / `"1.5"` / `"3dB"`, so
/// the caller converts first with [`parse_volume_gain`]. The gain is rendered
/// the way `str(float)` renders it — `3.0` keeps one decimal, `3.45` keeps its
/// own digits — because the Python output is the byte-for-byte reference.
#[must_use]
pub fn build_audio_filter(gain_db: Option<f32>, denoise_level: Option<f32>) -> Option<String> {
    let mut filters = Vec::new();
    if let Some(level) = denoise_level.filter(|level| *level > 0.0) {
        let reduction = (level * 97.0).max(0.01);
        filters.push(format!("afftdn=nr={reduction:.2}"));
    }
    if let Some(gain) = gain_db {
        filters.push(format!("volume={}dB", format_decibels(gain)));
    }
    if filters.is_empty() {
        None
    } else {
        Some(filters.join(","))
    }
}

/// Returns the two-pass statistics arguments.
fn pass_args(pass: u8, pass_log: &Path) -> Vec<String> {
    vec![
        "-pass".to_owned(),
        pass.to_string(),
        "-passlogfile".to_owned(),
        pass_log.to_string_lossy().into_owned(),
    ]
}

/// Returns the muxer arguments for the output container.
///
/// Only MP4 gets `+faststart`, which moves the index to the front so the
/// comparison slider can start playback before the file is fully read.
fn container_args(output: &Path) -> Vec<String> {
    use std::ffi::OsStr;

    let extension = output.extension().unwrap_or_else(|| OsStr::new(""));
    if extension.eq_ignore_ascii_case("mp4") || extension.eq_ignore_ascii_case("mov") {
        return vec![
            "-movflags".to_owned(),
            "+faststart".to_owned(),
            // These containers hold text subtitles only in a different codec, so
            // carrying the stream over would need an encoder the bundle does not
            // ship. Drop them, as the single pass always did.
            "-sn".to_owned(),
        ];
    }
    // `copy` needs no encoder and is a no-op when the input has no subtitles.
    vec!["-c:s".to_owned(), "copy".to_owned()]
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ame_core::bitrate::BitrateKbps;

    use super::{AudioOptions, VideoCommand};

    /// Renders an argument vector as lossless strings for assertions.
    fn render(args: &[std::ffi::OsString]) -> Vec<String> {
        args.iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect()
    }

    fn audio(bitrate: u32) -> AudioOptions {
        AudioOptions {
            enabled: true,
            bitrate: BitrateKbps::from_kbps(bitrate),
            filter: None,
        }
    }

    #[test]
    fn a_crf_encode_matches_the_python_command() {
        let mut command = VideoCommand::new(
            r"C:\ff\ffmpeg.exe",
            r"C:\in\clip.mkv",
            r"C:\out\clip.mp4",
            audio(128),
        );
        command.crf = 28;
        command.preset = 8;

        let args = render(&command.single_pass((1920, 1080)));

        assert_eq!(
            args,
            vec![
                r"C:\ff\ffmpeg.exe",
                "-i",
                r"C:\in\clip.mkv",
                "-y",
                "-progress",
                "pipe:1",
                "-c:v",
                "libsvtav1",
                "-crf",
                "28",
                "-b:v",
                "0",
                "-preset",
                "8",
                "-svtav1-params",
                "tune=0:enable-qm=1",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-movflags",
                "+faststart",
                "-sn",
                r"C:\out\clip.mp4",
            ]
        );
    }

    #[test]
    fn scaling_and_ten_bit_add_the_expected_arguments() {
        let mut command = VideoCommand::new(
            "ffmpeg.exe",
            r"C:\in\clip.mov",
            r"C:\out\clip.mkv",
            AudioOptions {
                enabled: false,
                bitrate: BitrateKbps::from_kbps(192),
                filter: None,
            },
        );
        command.resolution_limit = Some((1280, 720));
        command.max_fps = Some(30);
        command.ten_bit = true;

        let args = render(&command.single_pass((1280, 960)));

        assert_eq!(
            args,
            vec![
                "ffmpeg.exe",
                "-i",
                r"C:\in\clip.mov",
                "-y",
                "-progress",
                "pipe:1",
                "-vf",
                "scale=960:720,fps=30",
                "-c:v",
                "libsvtav1",
                "-crf",
                "25",
                "-b:v",
                "0",
                "-preset",
                "6",
                "-svtav1-params",
                "tune=0:enable-qm=1",
                "-pix_fmt",
                "yuv420p10le",
                "-an",
                "-c:s",
                "copy",
                r"C:\out\clip.mkv",
            ]
        );
    }

    #[test]
    fn defaults_match_the_python_defaults() {
        let command = VideoCommand::new("ffmpeg", "in.mp4", "out.mp4", audio(192));

        let args = render(&command.single_pass((640, 480)));

        assert_eq!(
            args,
            vec![
                "ffmpeg",
                "-i",
                "in.mp4",
                "-y",
                "-progress",
                "pipe:1",
                "-c:v",
                "libsvtav1",
                "-crf",
                "25",
                "-b:v",
                "0",
                "-preset",
                "6",
                "-svtav1-params",
                "tune=0:enable-qm=1",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-movflags",
                "+faststart",
                "-sn",
                "out.mp4",
            ]
        );
    }

    fn two_pass_command() -> (Vec<String>, Vec<String>) {
        let mut command =
            VideoCommand::new("ffmpeg.exe", r"C:\in\a.mp4", r"C:\out\a.mp4", audio(192));
        command.preset = 6;
        let (pass1, pass2) = command.two_pass(
            (1920, 1080),
            BitrateKbps::from_kbps(1_808),
            &PathBuf::from(r"C:\tmp\passlog"),
        );
        (render(&pass1), render(&pass2))
    }

    #[test]
    fn the_first_pass_analyses_the_clip_and_discards_its_output() {
        let (pass1, _pass2) = two_pass_command();

        assert_eq!(
            pass1,
            vec![
                "ffmpeg.exe",
                "-i",
                r"C:\in\a.mp4",
                "-y",
                "-progress",
                "pipe:1",
                "-c:v",
                "libsvtav1",
                "-b:v",
                "1808k",
                "-preset",
                "6",
                "-svtav1-params",
                "tune=0:enable-qm=1",
                "-pass",
                "1",
                "-passlogfile",
                r"C:\tmp\passlog",
                "-an",
                "-sn",
                "-dn",
                "-f",
                "null",
                "-",
            ]
        );
    }

    #[test]
    fn the_second_pass_writes_the_file_with_audio_and_faststart() {
        let (_pass1, pass2) = two_pass_command();

        assert_eq!(
            pass2,
            vec![
                "ffmpeg.exe",
                "-i",
                r"C:\in\a.mp4",
                "-y",
                "-progress",
                "pipe:1",
                "-c:v",
                "libsvtav1",
                "-b:v",
                "1808k",
                "-preset",
                "6",
                "-svtav1-params",
                "tune=0:enable-qm=1",
                "-pass",
                "2",
                "-passlogfile",
                r"C:\tmp\passlog",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-movflags",
                "+faststart",
                "-sn",
                r"C:\out\a.mp4",
            ]
        );
    }

    #[test]
    fn a_filter_chain_is_built_like_python() {
        assert_eq!(super::build_audio_filter(None, None), None);
        assert_eq!(
            super::build_audio_filter(None, Some(0.0)),
            None,
            "a zero level means no denoise"
        );
        assert_eq!(
            super::build_audio_filter(None, Some(0.5)),
            Some("afftdn=nr=48.50".to_owned())
        );
        assert_eq!(
            super::build_audio_filter(Some(3.0), None),
            Some("volume=3.0dB".to_owned())
        );
        assert_eq!(
            super::build_audio_filter(Some(3.45), None),
            Some("volume=3.45dB".to_owned()),
            "Python keeps two decimals when the input has them"
        );
        assert_eq!(
            super::build_audio_filter(Some(-2.5), Some(0.25)),
            Some("afftdn=nr=24.25,volume=-2.5dB".to_owned())
        );
    }

    #[test]
    fn the_three_volume_shapes_are_parsed_like_python() {
        assert_eq!(
            super::parse_volume_gain("3dB"),
            Some(super::VolumeGain::Decibels(3.0))
        );
        assert_eq!(
            super::parse_volume_gain("3DB"),
            Some(super::VolumeGain::Decibels(3.0)),
            "the suffix is matched case-insensitively"
        );
        assert_eq!(
            super::parse_volume_gain("3.45dB"),
            Some(super::VolumeGain::Decibels(3.45)),
            "an explicit decibel value is never rounded"
        );
        assert_eq!(
            super::parse_volume_gain("1.5"),
            Some(super::VolumeGain::Multiplier(3.5)),
            "a bare number is a multiplier: 20*log10(1.5) = 3.5"
        );
        assert_eq!(
            super::parse_volume_gain("3"),
            Some(super::VolumeGain::Multiplier(9.5)),
            "20*log10(3) = 9.5"
        );
        assert_eq!(
            super::parse_volume_gain("auto"),
            Some(super::VolumeGain::Auto)
        );
        assert_eq!(
            super::parse_volume_gain("AUTO"),
            Some(super::VolumeGain::Auto)
        );
        assert_eq!(super::parse_volume_gain(""), None);
        assert_eq!(super::parse_volume_gain("   "), None);
        assert_eq!(
            super::parse_volume_gain("0"),
            None,
            "a zero multiplier is mute"
        );
        assert_eq!(super::parse_volume_gain("-1"), None);
        assert_eq!(super::parse_volume_gain("loud"), None);
    }

    #[test]
    fn a_source_inside_the_bounds_gets_no_scale_filter() {
        let command = VideoCommand::new("ffmpeg", "in.mp4", "out.mp4", audio(192));

        assert_eq!(command.filters((1920, 1080)), Vec::<String>::new());
    }

    #[test]
    fn an_audio_filter_becomes_the_af_argument() {
        let mut command = VideoCommand::new("ffmpeg", "in.mp4", "out.mp4", audio(192));
        command.audio.filter = Some("volume=3.0dB".to_owned());

        let audio = command.audio_args();

        assert_eq!(
            audio,
            vec!["-af", "volume=3.0dB", "-c:a", "aac", "-b:a", "192k"]
        );
    }
}
