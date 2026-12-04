//! Runs `ffprobe` and reads its output.
//!
//! This is the only module in the workspace allowed to start a process:
//! `clippy.toml` lists `std::process::Command::new` under `disallowed-methods`,
//! so every other crate has to go through this wrapper.
//!
//! The streaming `ffmpeg` run loop (progress events, cancellation while the
//! encoder runs, the bounded stderr tail) lands with the job runner; the line
//! reader it needs is already here and tested.

use std::io::BufRead;
use std::process::{Command, Stdio};

use crate::error::FfmpegError;
use crate::probe::{MediaProbe, parse_probe};
use crate::tail::MAX_LINE_BYTES;

/// Runs `ffprobe` against one file.
#[derive(Debug, Clone)]
pub struct ProbeRunner {
    /// Path to the `ffprobe` binary.
    executable: String,
}

impl ProbeRunner {
    /// Creates a runner for the given binary.
    #[must_use]
    pub fn new(executable: &str) -> Self {
        Self {
            executable: executable.to_owned(),
        }
    }

    /// The argument list this runner passes to `ffprobe`.
    #[must_use]
    pub fn args(input: &str) -> Vec<String> {
        [
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            input,
        ]
        .iter()
        .map(|argument| (*argument).to_owned())
        .collect()
    }

    /// Probes `input` and parses the JSON document.
    ///
    /// # Errors
    ///
    /// Returns [`FfmpegError::Spawn`] when the binary cannot be started,
    /// [`FfmpegError::Exit`] when it exits with a failure status, and the probe
    /// errors from [`parse_probe`] when the document cannot be read.
    #[expect(
        clippy::disallowed_methods,
        reason = "ffprobe is started from this crate only, by design"
    )]
    pub fn probe(&self, input: &str) -> Result<MediaProbe, FfmpegError> {
        let output = Command::new(&self.executable)
            .args(Self::args(input))
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|error| FfmpegError::Spawn(format!("{}: {error}", self.executable)))?;
        if !output.status.success() {
            let reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(FfmpegError::Exit {
                code: output.status.code(),
                reason,
            });
        }
        parse_probe(&String::from_utf8_lossy(&output.stdout))
    }
}

/// Reads `\n`-separated lines, dropping anything past [`MAX_LINE_BYTES`].
///
/// The cap applies to the buffer as it is assembled, so a stream that never
/// emits a newline cannot grow it: the excess bytes of that line are discarded
/// and the line is delivered truncated. Invalid UTF-8 (a CP932 path on Windows,
/// for instance) is replaced instead of failing the read.
///
/// # Errors
///
/// Returns the I/O error from the reader; the callback cannot fail the read.
pub fn read_lines<R: BufRead>(mut reader: R, mut on_line: impl FnMut(&str)) -> std::io::Result<()> {
    let mut line: Vec<u8> = Vec::new();
    let mut chunk = [0_u8; 8_192];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        for byte in chunk.iter().take(read) {
            if *byte == b'\n' {
                on_line(&String::from_utf8_lossy(&line));
                line.clear();
            } else if line.len() < MAX_LINE_BYTES {
                line.push(*byte);
            }
        }
    }
    if !line.is_empty() {
        on_line(&String::from_utf8_lossy(&line));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ProbeRunner, read_lines};
    use crate::tail::MAX_LINE_BYTES;
    use std::io::Cursor;

    fn collect(input: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        read_lines(Cursor::new(input), |line| lines.push(line.to_owned())).expect("cursor reads");
        lines
    }

    #[test]
    fn the_probe_arguments_ask_for_the_json_document() {
        assert_eq!(
            ProbeRunner::args("clip.mp4"),
            [
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                "clip.mp4",
            ]
        );
    }

    #[test]
    fn lines_are_split_on_newlines() {
        assert_eq!(collect(b"one\ntwo\n"), ["one", "two"]);
    }

    #[test]
    fn a_trailing_line_without_a_newline_is_delivered() {
        assert_eq!(collect(b"one\ntwo"), ["one", "two"]);
    }

    #[test]
    fn carriage_returns_stay_for_the_consumer_to_strip() {
        // The progress parser and the log tail both trim CR themselves.
        assert_eq!(collect(b"frame=1\r\n"), ["frame=1\r"]);
    }

    #[test]
    fn a_line_longer_than_the_cap_is_truncated() {
        let long = "x".repeat(MAX_LINE_BYTES + 100);

        let lines = collect(long.as_bytes());

        assert_eq!(lines.len(), 1);
        assert_eq!(lines.first().map(String::len), Some(MAX_LINE_BYTES));
    }

    #[test]
    fn invalid_utf8_is_replaced_instead_of_failing() {
        let lines = collect(b"path=\xff\xfe\n");

        assert_eq!(lines.len(), 1);
        assert!(lines.first().is_some_and(|line| line.contains("path=")));
    }
}
