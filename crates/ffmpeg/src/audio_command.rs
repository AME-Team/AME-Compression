//! The MP3 encode command, mirroring `backend/audio.py:_build_audio_cmd`.
//!
//! Audio jobs still run in the Flask tree until Phase 3's audio slice lands;
//! this builder exists so the Rust path can be compared against the Python one
//! byte for byte before the switch.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The MP3 encoder `FFmpeg` ships.
pub const MP3_CODEC: &str = "libmp3lame";

/// Lowest bitrate the Python tree clamps to.
pub const MP3_BITRATE_MIN: u32 = 16;

/// Highest bitrate the Python tree clamps to.
pub const MP3_BITRATE_MAX: u32 = 320;

/// Reads the kbps a bitrate label means, without clamping.
///
/// The core helper clamps at the model layer, which would hide an
/// out-of-range value; here the raw number is needed to decide whether the
/// label has to be replaced.
fn parsed_kbps(text: &str) -> Option<u32> {
    let lower = text.trim().to_ascii_lowercase();
    let (number, scale) = lower.strip_suffix('m').map_or_else(
        || {
            lower
                .strip_suffix('k')
                .map_or((lower.as_str(), 1.0), |rest| (rest, 1.0))
        },
        |rest| (rest, 1_000.0),
    );
    let value = number.trim().parse::<f64>().ok()? * scale;
    value.round().to_string().parse::<u32>().ok()
}

/// One audio encode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioCommand {
    /// `FFmpeg` executable.
    pub ffmpeg: PathBuf,
    /// Source file.
    pub input: PathBuf,
    /// Destination `.mp3`.
    pub output: PathBuf,
    /// Bitrate exactly as the window sent it (`"192k"`, `"0.192M"`, `"256"`).
    ///
    /// Python keeps this string verbatim when it is inside the allowed range,
    /// so the command matches byte for byte; only out-of-range values are
    /// replaced.
    pub bitrate: String,
    /// Keep the source metadata.
    pub keep_metadata: bool,
    /// Optional `-af` chain (volume gain, denoise).
    pub filter: Option<String>,
}

impl AudioCommand {
    /// Builds a command with the defaults the window uses.
    #[must_use]
    pub fn new(
        ffmpeg: impl Into<PathBuf>,
        input: impl Into<PathBuf>,
        output: impl Into<PathBuf>,
        bitrate: impl Into<String>,
    ) -> Self {
        Self {
            ffmpeg: ffmpeg.into(),
            input: input.into(),
            output: output.into(),
            bitrate: bitrate.into(),
            // Python's model defaults `keep_metadata` to true.
            keep_metadata: true,
            filter: None,
        }
    }

    /// Returns the `-b:a` label the Python tree would pass.
    ///
    /// Inside `16..=320` the original text is kept untouched, which is what
    /// `backend/audio.py` does; only out-of-range values are replaced.
    #[must_use]
    pub fn bitrate_label(&self) -> String {
        match parsed_kbps(&self.bitrate) {
            Some(kbps) if kbps < MP3_BITRATE_MIN => format!("{MP3_BITRATE_MIN}k"),
            Some(kbps) if kbps > MP3_BITRATE_MAX => format!("{MP3_BITRATE_MAX}k"),
            _ => self.bitrate.clone(),
        }
    }

    /// Builds the argument vector, in the order the Python tree uses.
    #[must_use]
    pub fn args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            self.ffmpeg.as_os_str().to_owned(),
            OsString::from("-i"),
            self.input.as_os_str().to_owned(),
            OsString::from("-y"),
        ];
        // An empty chain would be passed as `-af ""`, which `FFmpeg` rejects.
        if let Some(filter) = self.filter.as_ref().filter(|chain| !chain.is_empty()) {
            args.push(OsString::from("-af"));
            args.push(OsString::from(filter));
        }
        args.push(OsString::from("-c:a"));
        args.push(OsString::from(MP3_CODEC));
        args.push(OsString::from("-b:a"));
        args.push(OsString::from(self.bitrate_label()));
        if self.keep_metadata {
            args.push(OsString::from("-map_metadata"));
            args.push(OsString::from("0"));
        }
        args.push(self.output.as_os_str().to_owned());
        args
    }

    /// Builds the default output path next to the input.
    #[must_use]
    pub fn default_output(input: &Path) -> PathBuf {
        let parent = input.parent().unwrap_or_else(|| Path::new(""));
        let stem = input.file_stem().map_or_else(
            || "audio".to_owned(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        parent.join(format!("{stem}_compressed.mp3"))
    }
}

#[cfg(test)]
mod tests {
    use super::{AudioCommand, MP3_BITRATE_MAX, MP3_BITRATE_MIN};
    use std::path::{Path, PathBuf};

    fn command() -> AudioCommand {
        AudioCommand::new(
            "ffmpeg",
            "/tmp/clip.m4a",
            "/tmp/clip_compressed.mp3",
            "192k",
        )
    }

    fn rendered(audio: &AudioCommand) -> Vec<String> {
        audio
            .args()
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn the_argument_order_matches_python() {
        assert_eq!(
            rendered(&command()),
            vec![
                "ffmpeg",
                "-i",
                "/tmp/clip.m4a",
                "-y",
                "-c:a",
                "libmp3lame",
                "-b:a",
                "192k",
                "-map_metadata",
                "0",
                "/tmp/clip_compressed.mp3",
            ]
        );
    }

    #[test]
    fn metadata_is_kept_by_default_and_skipped_on_request() {
        let mut audio = command();
        assert!(audio.keep_metadata, "Python's model defaults to true");
        audio.keep_metadata = false;
        assert!(!rendered(&audio).contains(&"-map_metadata".to_owned()));
    }

    #[test]
    fn a_filter_is_inserted_after_the_overwrite_flag() {
        let mut audio = command();
        audio.filter = Some("volume=3.0dB".to_owned());
        assert_eq!(
            rendered(&audio),
            vec![
                "ffmpeg",
                "-i",
                "/tmp/clip.m4a",
                "-y",
                "-af",
                "volume=3.0dB",
                "-c:a",
                "libmp3lame",
                "-b:a",
                "192k",
                "-map_metadata",
                "0",
                "/tmp/clip_compressed.mp3",
            ]
        );
    }

    #[test]
    fn an_empty_filter_is_not_passed() {
        let mut audio = command();
        audio.filter = Some(String::new());
        assert!(!rendered(&audio).contains(&"-af".to_owned()));
    }

    #[test]
    fn a_bitrate_inside_the_range_keeps_the_original_text() {
        let mut audio = command();
        audio.bitrate = "0.192M".to_owned();
        assert_eq!(audio.bitrate_label(), "0.192M");
        audio.bitrate = "256".to_owned();
        assert_eq!(audio.bitrate_label(), "256");
    }

    #[test]
    fn a_bitrate_outside_the_range_is_replaced() {
        let mut audio = command();
        audio.bitrate = "4".to_owned();
        assert_eq!(audio.bitrate_label(), format!("{MP3_BITRATE_MIN}k"));
        audio.bitrate = "999".to_owned();
        assert_eq!(audio.bitrate_label(), format!("{MP3_BITRATE_MAX}k"));
    }

    #[test]
    fn the_default_output_sits_next_to_the_input() {
        assert_eq!(
            AudioCommand::default_output(Path::new("/tmp/clip.m4a")),
            PathBuf::from("/tmp/clip_compressed.mp3")
        );
    }
}
