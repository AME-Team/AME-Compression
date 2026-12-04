//! Errors this crate reports to its callers.
//!
//! Every message is written for a user: the Tauri command layer shows the
//! `Display` text as-is, so it names the file and what was wrong with it rather
//! than an internal code (AGENTS.md §3.2).

use std::fmt;

/// Something the `FFmpeg` integration could not do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FfmpegError {
    /// `ffprobe` returned a document this crate cannot read.
    Probe(String),
    /// A numeric field in the `ffprobe` output was not a number.
    Number(String),
    /// The `-progress` stream reported a status this crate does not know.
    Progress(String),
}

impl fmt::Display for FfmpegError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Probe(detail) => {
                write!(formatter, "メディア情報を読み取れませんでした（{detail}）")
            }
            Self::Number(detail) => {
                write!(formatter, "メディア情報の数値が不正です（{detail}）")
            }
            Self::Progress(detail) => {
                write!(formatter, "進捗情報を読み取れませんでした（{detail}）")
            }
        }
    }
}

impl std::error::Error for FfmpegError {}

#[cfg(test)]
mod tests {
    use super::FfmpegError;

    #[test]
    fn every_variant_names_the_problem_for_the_user() {
        let messages = [
            FfmpegError::Probe("streams is missing".to_owned()).to_string(),
            FfmpegError::Number("frame = abc".to_owned()).to_string(),
            FfmpegError::Progress("progress=sideways".to_owned()).to_string(),
        ];
        for message in messages {
            assert!(message.contains('（'), "{message} keeps the detail");
            assert!(message.ends_with('）'), "{message} closes the parenthesis");
        }
    }
}
