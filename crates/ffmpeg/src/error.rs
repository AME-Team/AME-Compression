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
    /// The binary could not be started.
    Spawn(String),
    /// The binary ran past its timeout and was killed.
    Timeout(String),
    /// The binary could not be waited for after it was started.
    Wait(String),
    /// The binary ran but exited with a failure status.
    Exit {
        /// Process exit code, when the OS reported one.
        code: Option<i32>,
        /// Last stderr the process wrote, trimmed.
        reason: String,
    },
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
            Self::Spawn(detail) => {
                write!(formatter, "実行ファイルを起動できませんでした（{detail}）")
            }
            Self::Wait(detail) => {
                write!(
                    formatter,
                    "プロセスの終了を待機できませんでした（{detail}）"
                )
            }
            Self::Timeout(detail) => {
                write!(formatter, "処理が時間内に終わりませんでした（{detail}）")
            }
            Self::Exit { code, reason } => match code {
                Some(exit_code) => write!(
                    formatter,
                    "処理が異常終了しました（終了コード {exit_code}: {reason}）"
                ),
                None => write!(formatter, "処理が異常終了しました（{reason}）"),
            },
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
            FfmpegError::Spawn("ffprobe: not found".to_owned()).to_string(),
            FfmpegError::Timeout("ffprobe did not finish within 30s".to_owned()).to_string(),
            FfmpegError::Exit {
                code: Some(1),
                reason: "Invalid data".to_owned(),
            }
            .to_string(),
        ];
        for message in messages {
            assert!(message.contains('（'), "{message} keeps the detail");
            assert!(message.ends_with('）'), "{message} closes the parenthesis");
        }
    }
}
