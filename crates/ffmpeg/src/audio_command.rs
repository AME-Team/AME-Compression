//! The MP3 encode command, mirroring `backend/audio.py:_build_audio_cmd`.
//!
//! Audio jobs still run in the Flask tree until Phase 3's audio slice lands;
//! this builder exists so the Rust path can be compared against the Python one
//! byte for byte before the switch.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ame_core::bitrate::BitrateKbps;

/// The MP3 encoder `FFmpeg` ships.
pub const MP3_CODEC: &str = "libmp3lame";

/// Lowest bitrate the Python tree clamps to.
pub const MP3_BITRATE_MIN: u32 = 16;

/// Highest bitrate the Python tree clamps to.
pub const MP3_BITRATE_MAX: u32 = 320;

/// One audio encode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioCommand {
    /// `FFmpeg` executable.
    pub ffmpeg: PathBuf,
    /// Source file.
    pub input: PathBuf,
    /// Destination `.mp3`.
    pub output: PathBuf,
    /// Requested bitrate, clamped to [`MP3_BITRATE_MIN`]..=[`MP3_BITRATE_MAX`].
    pub bitrate: BitrateKbps,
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
        bitrate: BitrateKbps,
    ) -> Self {
        Self {
            ffmpeg: ffmpeg.into(),
            input: input.into(),
            output: output.into(),
            bitrate,
            keep_metadata: false,
            filter: None,
        }
    }

    /// Clamps the bitrate the way the Python tree does.
    #[must_use]
    pub fn clamped_bitrate(&self) -> u32 {
        self.bitrate.value().clamp(MP3_BITRATE_MIN, MP3_BITRATE_MAX)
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
        if let Some(filter) = &self.filter {
            args.push(OsString::from("-af"));
            args.push(OsString::from(filter));
        }
        args.push(OsString::from("-c:a"));
        args.push(OsString::from(MP3_CODEC));
        args.push(OsString::from("-b:a"));
        args.push(OsString::from(format!("{}k", self.clamped_bitrate())));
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
    use ame_core::bitrate::BitrateKbps;
    use std::path::{Path, PathBuf};

    fn command() -> AudioCommand {
        AudioCommand::new(
            "ffmpeg",
            "/tmp/clip.m4a",
            "/tmp/clip_compressed.mp3",
            BitrateKbps::from_kbps(192),
        )
    }

    #[test]
    fn the_argument_order_matches_python() {
        let args: Vec<String> = command()
            .args()
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "ffmpeg",
                "-i",
                "/tmp/clip.m4a",
                "-y",
                "-c:a",
                "libmp3lame",
                "-b:a",
                "192k",
                "/tmp/clip_compressed.mp3",
            ]
        );
    }

    #[test]
    fn a_filter_and_metadata_are_inserted_where_python_puts_them() {
        let mut audio = command();
        audio.filter = Some("volume=3.0dB".to_owned());
        audio.keep_metadata = true;
        let args: Vec<String> = audio
            .args()
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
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
    fn the_bitrate_is_clamped() {
        let low = AudioCommand::new(
            "ffmpeg",
            "/tmp/a.m4a",
            "/tmp/a.mp3",
            BitrateKbps::from_kbps(4),
        );
        assert_eq!(low.clamped_bitrate(), MP3_BITRATE_MIN);
        let high = AudioCommand::new(
            "ffmpeg",
            "/tmp/a.m4a",
            "/tmp/a.mp3",
            BitrateKbps::from_kbps(999),
        );
        assert_eq!(high.clamped_bitrate(), MP3_BITRATE_MAX);
    }

    #[test]
    fn the_default_output_sits_next_to_the_input() {
        assert_eq!(
            AudioCommand::default_output(Path::new("/tmp/clip.m4a")),
            PathBuf::from("/tmp/clip_compressed.mp3")
        );
    }
}
