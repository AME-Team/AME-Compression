//! Runs `ffprobe` and reads its output.
//!
//! This is the only module in the workspace allowed to start a process:
//! `clippy.toml` lists `std::process::Command::new` under `disallowed-methods`,
//! so every other crate has to go through this wrapper.
//!
//! The streaming `ffmpeg` run loop (progress events, cancellation while the
//! encoder runs, the bounded stderr tail) lands with the job runner; the line
//! reader it needs is already here and tested.

use std::collections::VecDeque;
use std::io::{BufRead, ErrorKind, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::error::FfmpegError;
use crate::probe::{MediaProbe, parse_probe};
use crate::tail::MAX_LINE_BYTES;

/// How long `ffprobe` may run before the runner kills it.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Most of a broken file still reports readable JSON; this cap keeps a runaway
/// stream from filling memory.
const MAX_STDOUT_BYTES: usize = 2 * 1024 * 1024;

/// stderr only carries warnings; keep its head for the error message.
const MAX_STDERR_BYTES: usize = 64 * 1024;

/// Poll interval while waiting for the child.
const WAIT_POLL: Duration = Duration::from_millis(25);

/// Runs `ffprobe` against one file.
#[derive(Debug, Clone)]
pub struct ProbeRunner {
    /// Path to the `ffprobe` binary.
    executable: String,
    /// How long the probe may run before it is killed.
    timeout: Duration,
}

impl ProbeRunner {
    /// Creates a runner for the given binary with the default timeout.
    #[must_use]
    pub fn new(executable: &str) -> Self {
        Self {
            executable: executable.to_owned(),
            timeout: PROBE_TIMEOUT,
        }
    }

    /// Overrides the timeout, so a caller can fail faster on a slow share.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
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
            // A file called "-1.mp3" would otherwise be read as an option.
            "--",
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
    /// [`FfmpegError::Timeout`] when it runs past the timeout (the child is
    /// killed first), [`FfmpegError::Exit`] when it exits with a failure status,
    /// and the probe errors from [`parse_probe`] when the document cannot be
    /// read.
    #[expect(
        clippy::disallowed_methods,
        reason = "ffprobe is started from this crate only, by design"
    )]
    pub fn probe(&self, input: &str) -> Result<MediaProbe, FfmpegError> {
        let mut command = Command::new(&self.executable);
        let _ = command.args(Self::args(input));
        let _ = command.stdin(Stdio::null());
        let _ = command.stdout(Stdio::piped());
        let _ = command.stderr(Stdio::piped());
        let mut child = hide_console(&mut command)
            .spawn()
            .map_err(|error| FfmpegError::Spawn(format!("{}: {error}", self.executable)))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| FfmpegError::Spawn("stdout pipe was not captured".to_owned()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| FfmpegError::Spawn("stderr pipe was not captured".to_owned()))?;
        let stdout_handle = std::thread::spawn(move || drain_capped(stdout, MAX_STDOUT_BYTES));
        let stderr_handle = std::thread::spawn(move || drain_tail(stderr, MAX_STDERR_BYTES));

        let status = match wait_with_timeout(&mut child, self.timeout) {
            Ok(status) => status,
            Err(error) => {
                // The readers only finish once the pipes close; join them so no
                // thread outlives the failure.
                drop(stdout_handle.join());
                drop(stderr_handle.join());
                return Err(error);
            }
        };
        let (document, document_truncated) = stdout_handle.join().map_err(|_thread| {
            FfmpegError::Spawn("the stdout reader stopped unexpectedly".to_owned())
        })?;
        let (diagnostics, _diagnostics_truncated) = stderr_handle.join().map_err(|_thread| {
            FfmpegError::Spawn("the stderr reader stopped unexpectedly".to_owned())
        })?;

        interpret(
            status.success(),
            status.code(),
            &diagnostics,
            &document,
            document_truncated,
        )
    }
}

/// Turns the finished child into a probe result, so the exit path is testable
/// without starting a process.
fn interpret(
    success: bool,
    code: Option<i32>,
    diagnostics: &[u8],
    document: &[u8],
    truncated: bool,
) -> Result<MediaProbe, FfmpegError> {
    if !success {
        return Err(FfmpegError::Exit {
            code,
            reason: String::from_utf8_lossy(diagnostics).trim().to_owned(),
        });
    }
    if truncated {
        return Err(FfmpegError::Probe(format!(
            "ffprobe の出力が大きすぎます（上限 {MAX_STDOUT_BYTES} バイト）"
        )));
    }
    parse_probe(&String::from_utf8_lossy(document))
}

/// Command handle whose console flag has been applied.
///
/// Wrapping it keeps the flag mandatory: a mutant that replaces the body of
/// [`hide_console`] cannot produce one of these, so it is reported as unviable
/// instead of surviving.
struct Spawnable<'a>(&'a mut Command);

impl Spawnable<'_> {
    /// Starts the process.
    fn spawn(self) -> std::io::Result<Child> {
        self.0.spawn()
    }
}

/// Keeps the console window hidden: the shell is a GUI process, and starting a
/// console binary would otherwise flash a window on every probe.
///
/// The non-Windows arm exists only so this crate's unit tests run on the Linux
/// development machine; the product ships for Windows x64.
#[cfg(windows)]
fn hide_console(command: &mut Command) -> Spawnable<'_> {
    use std::os::windows::process::CommandExt;

    /// `CREATE_NO_WINDOW` from the Windows process creation flags.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let _ = command.creation_flags(CREATE_NO_WINDOW);
    Spawnable(command)
}

/// No console to hide outside Windows (tests only).
#[cfg(not(windows))]
const fn hide_console(command: &mut Command) -> Spawnable<'_> {
    Spawnable(command)
}

/// Waits for the child, killing it once the timeout expires.
fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Result<ExitStatus, FfmpegError> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) => {
                return Err(FfmpegError::Spawn(format!(
                    "waiting for ffprobe failed: {error}"
                )));
            }
        }
        if started.elapsed() >= timeout {
            let kill_error = child.kill().err();
            // Reap either way: `Child`'s Drop does not wait, and an un-reaped
            // child would linger as a zombie on Unix.
            let reaped = child.wait();
            drop(reaped);
            if let Some(error) = kill_error {
                return Err(FfmpegError::Timeout(format!(
                    "ffprobe did not finish within {} and could not be stopped: {error}",
                    format_timeout(timeout)
                )));
            }
            return Err(FfmpegError::Timeout(format!(
                "ffprobe did not finish within {}",
                format_timeout(timeout)
            )));
        }
        std::thread::park_timeout(WAIT_POLL);
    }
}

/// Renders a timeout for the user without losing the fraction.
///
/// `Duration::as_secs` truncates, so a 120 ms budget would read as `0s` and a
/// 1.5 s budget as `1s`; both would understate how long the process was given.
fn format_timeout(timeout: Duration) -> String {
    let millis = timeout.as_millis();
    if millis < 1_000 {
        format!("{millis}ms")
    } else if millis.is_multiple_of(1_000) {
        format!("{}s", timeout.as_secs())
    } else {
        format!("{:.1}s", timeout.as_secs_f64())
    }
}

/// Reads a pipe to the end, keeping the **last** `limit` bytes.
///
/// The final line of stderr carries the reason `FFmpeg` stopped, so the tail is
/// more useful in the error message than the head.
fn drain_tail<R: Read>(mut reader: R, limit: usize) -> (Vec<u8>, bool) {
    let mut kept: VecDeque<u8> = VecDeque::new();
    let mut truncated = false;
    let mut chunk = [0_u8; 8_192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                for byte in chunk.iter().take(read) {
                    if kept.len() == limit {
                        let _removed = kept.pop_front();
                        truncated = true;
                    }
                    kept.push_back(*byte);
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_error) => break,
        }
    }
    (kept.into_iter().collect(), truncated)
}

/// Reads a pipe to the end, keeping at most `limit` bytes.
///
/// The rest is still consumed: a full pipe would block the child forever.
fn drain_capped<R: Read>(mut reader: R, limit: usize) -> (Vec<u8>, bool) {
    let mut kept: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut chunk = [0_u8; 8_192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                let room = limit.saturating_sub(kept.len());
                let take = read.min(room);
                if let Some(bytes) = chunk.get(..take) {
                    kept.extend_from_slice(bytes);
                }
                if read > room {
                    truncated = true;
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_error) => break,
        }
    }
    (kept, truncated)
}

/// Reads `\n`-separated lines, dropping anything past [`MAX_LINE_BYTES`].
///
/// The cap applies to the buffer as it is assembled, so a stream that never
/// emits a newline cannot grow it: the excess bytes of that line are discarded
/// and the line is delivered truncated on a character boundary. Invalid UTF-8
/// (a CP932 path on Windows, for instance) is replaced instead of failing.
///
/// # Errors
///
/// Returns the I/O error from the reader; the callback cannot fail the read.
pub fn read_lines<R: BufRead>(mut reader: R, mut on_line: impl FnMut(&str)) -> std::io::Result<()> {
    let mut line: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut chunk = [0_u8; 8_192];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        for byte in chunk.iter().take(read) {
            if *byte == b'\n' {
                on_line(&decode(&line, truncated));
                line.clear();
                truncated = false;
            } else if line.len() < MAX_LINE_BYTES {
                line.push(*byte);
            } else {
                truncated = true;
            }
        }
    }
    if !line.is_empty() {
        on_line(&decode(&line, truncated));
    }
    Ok(())
}

/// Turns a capped byte line into text, dropping an incomplete trailing sequence.
fn decode(bytes: &[u8], truncated: bool) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if truncated {
        // The cap can cut a multi-byte character in half; every replacement
        // character it produced belongs to the cut, not to the message.
        while text.ends_with('\u{fffd}') {
            let _removed = text.pop();
        }
    }
    text
}

/// A process that outlives the test timeout, on either platform.
#[cfg(test)]
#[cfg(windows)]
#[expect(
    clippy::disallowed_methods,
    reason = "the timeout test needs a helper process, not ffprobe"
)]
fn slow_command() -> Command {
    let mut command = Command::new("ping");
    let _ = command.args(["-n", "6", "127.0.0.1"]);
    command
}

/// A process that outlives the test timeout, on either platform.
#[cfg(test)]
#[cfg(not(windows))]
#[expect(
    clippy::disallowed_methods,
    reason = "the timeout test needs a helper process, not ffprobe"
)]
fn slow_command() -> Command {
    let mut command = Command::new("sleep");
    let _ = command.arg("5");
    command
}

#[cfg(test)]
mod tests {
    use super::{
        ProbeRunner, drain_capped, drain_tail, interpret, read_lines, slow_command,
        wait_with_timeout,
    };
    use crate::error::FfmpegError;
    use crate::tail::MAX_LINE_BYTES;
    use std::io::Cursor;
    use std::time::Duration;

    /// Returns `Interrupted` once, then the payload: a pipe can do this.
    struct InterruptedOnce {
        /// Whether the interruption was already reported.
        interrupted: bool,
        /// Bytes handed out after the interruption.
        payload: &'static [u8],
    }

    impl std::io::Read for InterruptedOnce {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
            }
            let length = self.payload.len().min(buffer.len());
            if length == 0 {
                return Ok(0);
            }
            if let Some(target) = buffer.get_mut(..length) {
                target.copy_from_slice(&self.payload[..length]);
            }
            self.payload = &self.payload[length..];
            Ok(length)
        }
    }

    /// Fails once with a non-`Interrupted` error, then offers data.
    ///
    /// A correct drain stops at the error; one that retries every error would
    /// return the payload instead, which is what the test detects.
    struct FailingOnce {
        /// Whether the failure was already reported.
        failed: bool,
        /// Bytes offered after the failure.
        payload: &'static [u8],
    }

    impl std::io::Read for FailingOnce {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if !self.failed {
                self.failed = true;
                return Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
            }
            let length = self.payload.len().min(buffer.len());
            if length == 0 {
                return Ok(0);
            }
            if let Some(target) = buffer.get_mut(..length) {
                target.copy_from_slice(&self.payload[..length]);
            }
            self.payload = &self.payload[length..];
            Ok(length)
        }
    }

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
                "--",
                "clip.mp4",
            ]
        );
    }

    #[test]
    fn a_custom_timeout_is_kept() {
        let runner = ProbeRunner::new("ffprobe").with_timeout(Duration::from_secs(2));

        assert_eq!(runner.timeout, Duration::from_secs(2));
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
    fn a_multibyte_character_split_by_the_cap_is_dropped_whole() {
        // Four-byte characters, so the cap falls inside one of them.
        let long = "😀".repeat(MAX_LINE_BYTES);

        let lines = collect(long.as_bytes());

        let line = lines.first().expect("one line");
        assert!(
            line.len() <= MAX_LINE_BYTES,
            "line was {} bytes",
            line.len()
        );
        assert!(!line.contains('\u{fffd}'), "no broken character leaks in");
        assert!(line.chars().all(|character| character == '😀'));
    }

    #[test]
    fn invalid_utf8_is_replaced_instead_of_failing() {
        let lines = collect(b"path=\xff\xfe\n");

        assert_eq!(lines.len(), 1);
        assert!(lines.first().is_some_and(|line| line.contains("path=")));
    }

    #[test]
    fn a_successful_run_returns_the_probed_media() {
        let document = br#"{"streams": [], "format": {"duration": "2.0"}}"#;

        let probe = interpret(true, Some(0), b"", document, false).expect("the document is valid");

        assert_eq!(probe.duration_ms, Some(2_000));
    }

    #[test]
    fn a_failed_run_reports_the_exit_code_and_the_stderr_tail() {
        let error =
            interpret(false, Some(1), b"Invalid data found\n", b"", false).expect_err("must fail");

        assert!(
            matches!(error, FfmpegError::Exit { code: Some(1), .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("終了コード 1"), "{error}");
    }

    #[test]
    fn a_failed_run_without_a_code_still_explains_itself() {
        let error = interpret(false, None, b"killed", b"", false).expect_err("must fail");

        assert!(
            matches!(error, FfmpegError::Exit { code: None, .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("異常終了"), "{error}");
    }

    #[test]
    fn an_oversized_document_is_reported_instead_of_parsed() {
        let error = interpret(true, Some(0), b"", b"{}", true).expect_err("must fail");

        assert!(matches!(error, FfmpegError::Probe(_)), "{error:?}");
        assert!(error.to_string().contains("大きすぎます"), "{error}");
    }

    #[test]
    fn an_interrupted_read_is_retried() {
        let reader = InterruptedOnce {
            interrupted: false,
            payload: b"after the interruption",
        };

        let (kept, truncated) = drain_capped(reader, 1_024);

        assert_eq!(String::from_utf8_lossy(&kept), "after the interruption");
        assert!(!truncated);
    }

    #[test]
    fn the_output_caps_are_the_documented_sizes() {
        assert_eq!(super::MAX_STDOUT_BYTES, 2_097_152);
        assert_eq!(super::MAX_STDERR_BYTES, 65_536);
    }

    #[test]
    fn an_interrupted_read_is_retried_in_the_tail_drain() {
        let reader = InterruptedOnce {
            interrupted: false,
            payload: b"after the interruption",
        };

        let (kept, truncated) = drain_tail(reader, 1_024);

        assert_eq!(String::from_utf8_lossy(&kept), "after the interruption");
        assert!(!truncated);
    }

    #[test]
    fn a_broken_pipe_stops_the_drain_instead_of_retrying() {
        let reader = FailingOnce {
            failed: false,
            payload: b"must not be read",
        };
        let (kept, truncated) = drain_capped(reader, 1_024);

        assert_eq!(kept, Vec::<u8>::new());
        assert!(!truncated);
    }

    #[test]
    fn a_broken_pipe_stops_the_tail_drain_instead_of_retrying() {
        let reader = FailingOnce {
            failed: false,
            payload: b"must not be read",
        };
        let (kept, truncated) = drain_tail(reader, 1_024);

        assert_eq!(kept, Vec::<u8>::new());
        assert!(!truncated);
    }

    #[test]
    fn an_exact_fit_is_not_truncated() {
        let (kept, truncated) = drain_capped(Cursor::new(vec![b'a'; 10]), 10);

        assert_eq!(kept.len(), 10);
        assert!(!truncated, "a pipe that fits must not report truncation");
    }

    #[test]
    fn one_byte_over_the_cap_is_truncated() {
        let (kept, truncated) = drain_capped(Cursor::new(vec![b'a'; 11]), 10);

        assert_eq!(kept.len(), 10);
        assert!(truncated);
    }

    #[test]
    fn an_exact_tail_fit_is_not_truncated() {
        let (kept, truncated) = drain_tail(Cursor::new(vec![b'b'; 10]), 10);

        assert_eq!(kept.len(), 10);
        assert!(!truncated);
    }

    #[test]
    fn one_byte_over_the_tail_cap_is_truncated() {
        let (kept, truncated) = drain_tail(Cursor::new(vec![b'b'; 11]), 10);

        assert_eq!(kept.len(), 10);
        assert!(truncated);
    }

    #[test]
    fn a_hung_child_is_killed_and_reaped() {
        let started = std::time::Instant::now();
        let mut child = slow_command()
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the helper process starts");

        let error = wait_with_timeout(&mut child, Duration::from_millis(120))
            .expect_err("the child must be killed");

        assert!(matches!(error, FfmpegError::Timeout(_)), "{error:?}");
        assert!(
            started.elapsed() >= Duration::from_millis(100),
            "the wait must actually elapse before killing"
        );
    }

    #[test]
    fn a_short_timeout_is_reported_in_milliseconds() {
        assert_eq!(super::format_timeout(Duration::from_millis(120)), "120ms");
        assert_eq!(super::format_timeout(Duration::from_millis(999)), "999ms");
    }

    #[test]
    fn a_whole_number_of_seconds_keeps_the_plain_form() {
        assert_eq!(super::format_timeout(Duration::from_secs(1)), "1s");
        assert_eq!(super::format_timeout(Duration::from_secs(30)), "30s");
    }

    #[test]
    fn a_fractional_second_keeps_its_fraction() {
        assert_eq!(super::format_timeout(Duration::from_millis(1_500)), "1.5s");
        assert_eq!(
            super::format_timeout(Duration::from_millis(30_500)),
            "30.5s"
        );
    }

    #[test]
    fn a_drained_tail_keeps_the_last_bytes() {
        let input = b"first error\nsecond error";

        let (kept, truncated) = drain_tail(Cursor::new(input), 10);

        let text = String::from_utf8_lossy(&kept);
        assert_eq!(text.len(), 10);
        assert!(text.ends_with("error"), "kept {text}");
        assert!(truncated);
    }

    #[test]
    fn a_drained_pipe_keeps_only_the_cap() {
        let input = vec![b'a'; 100];

        let (kept, truncated) = drain_capped(Cursor::new(input), 10);

        assert_eq!(kept.len(), 10);
        assert!(truncated, "the caller has to know the output was cut");
    }
}
