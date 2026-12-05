//! Streaming execution of an `FFmpeg` encode.
//!
//! Progress comes from `-progress pipe:1`, which [`crate::VideoCommand`] always
//! passes: that stream is line-separated `key=value` output on stdout, and
//! [`ProgressParser`] emits an update on each `progress=` line. Stderr carries
//! the banners, warnings and the final `Stream mapping`; its default status
//! line is rewritten with `\r` instead of `\n`, so `pump_lines` joins those
//! fragments into one bounded line rather than treating them as progress. The
//! loop keeps only the non-progress lines in a [`LogTail`] for failure reports
//! and stops the process as soon as the caller cancels.
//!
//! Mirrors `backend/video.py:_run_ffmpeg`, which merges the two pipes and
//! checks the cancellation source once per line. Reading them separately lets
//! the loop notice cancellation even when the encoder is silent.

use std::ffi::OsString;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use crate::cancel::CancelToken;
use crate::error::FfmpegError;
use crate::process;
use crate::progress::{ProgressParser, ProgressUpdate};
use crate::tail::LogTail;

/// How often the loop wakes up to check for cancellation.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How many non-progress lines are kept for the failure report.
const LOG_LINES: usize = 64;

/// Longest line kept from either pipe.
///
/// `FFmpeg` writes its `\r`-updated statistics can grow without a newline; only the
/// beginning of such a line carries the counters the parser needs.
const MAX_LINE_BYTES: usize = 4_096;

/// How the encode finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeExit {
    /// `FFmpeg` exited on its own; the payload is its exit code.
    Finished(Option<i32>),
    /// The caller asked to stop, so the process was killed.
    Cancelled,
}

/// Result of one `FFmpeg` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeOutcome {
    /// How the process ended.
    pub exit: EncodeExit,
    /// The last non-progress lines, used to explain a failure.
    pub log: LogTail,
}

/// Runs one encode, forwarding every progress update to `on_progress`.
///
/// The caller builds the command, so this function owns only the loop: pipes,
/// cancellation, reaping and the log tail. There is deliberately no timeout: an
/// encode of a feature-length film is legitimate, so the job queue owns the
/// deadline instead.
///
/// # Errors
///
/// Returns [`FfmpegError::Spawn`] when the process cannot be started and
/// [`FfmpegError::Wait`] when it cannot be reaped. A malformed progress line
/// does not stop the encode: it is recorded in the log instead.
pub fn run(
    mut command: Command,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(ProgressUpdate),
) -> Result<EncodeOutcome, FfmpegError> {
    let _ = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child =
        process::spawn(&mut command).map_err(|error| FfmpegError::Spawn(error.to_string()))?;
    let mut guard = ChildGuard::new(child);

    let (sender, receiver) = channel::<String>();
    let mut readers = Vec::new();
    if let Some(stdout) = guard.child_mut().stdout.take() {
        let sink = sender.clone();
        readers.push(thread::spawn(move || pump_lines(stdout, &sink)));
    }
    if let Some(stderr) = guard.child_mut().stderr.take() {
        let sink = sender.clone();
        readers.push(thread::spawn(move || pump_lines(stderr, &sink)));
    }
    drop(sender);

    let mut parser = ProgressParser::new();
    let mut log = LogTail::new(LOG_LINES);
    let cancelled = drain(&receiver, &mut parser, &mut log, cancel, on_progress);

    let status = if cancelled {
        guard.terminate(&mut log);
        None
    } else {
        Some(guard.wait()?)
    };

    for reader in readers {
        let _joined = reader.join();
    }

    let exit = status.map_or(EncodeExit::Cancelled, |finished| {
        EncodeExit::Finished(finished.code())
    });
    Ok(EncodeOutcome { exit, log })
}

/// Builds a [`Command`] from an argument vector, program first.
///
/// The shell cannot call `Command::new` itself (the workspace lints reserve
/// spawning for this crate), so the argument vector a [`crate::VideoCommand`]
/// produces is turned into a process here.
#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "turning the built argument vector into the ffmpeg process is this crate's job"
)]
pub fn command_from_args(args: &[OsString]) -> Option<Command> {
    let mut iter = args.iter();
    let program = iter.next()?;
    let mut command = Command::new(program);
    let _ = command.args(iter);
    Some(command)
}

/// Owns the child process so an early return — including a panic in the
/// progress callback — still kills and reaps it.
struct ChildGuard {
    /// The running process.
    child: Child,
    /// Whether `Drop` still has to clean up.
    armed: bool,
}

impl ChildGuard {
    /// Takes ownership of a spawned child.
    const fn new(child: Child) -> Self {
        Self { child, armed: true }
    }

    /// Exposes the pipes so they can be moved into the reader threads.
    const fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    /// Waits for a normal exit and marks the child as reaped.
    fn wait(&mut self) -> Result<std::process::ExitStatus, FfmpegError> {
        let status = self
            .child
            .wait()
            .map_err(|error| FfmpegError::Wait(error.to_string()))?;
        self.armed = false;
        Ok(status)
    }

    /// Kills the process and reaps it, recording a failure to stop.
    fn terminate(&mut self, log: &mut LogTail) {
        self.armed = false;
        if let Err(error) = self.child.kill() {
            log.push(&format!("プロセスを停止できませんでした: {error}"));
        }
        drop(self.child.wait());
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

/// Progress keys `FFmpeg` writes as `key=value`; they must not reach the log.
const PROGRESS_KEYS: &[&str] = &[
    "bitrate",
    "drop_frames",
    "dup_frames",
    "fps",
    "frame",
    "out_time",
    "out_time_ms",
    "out_time_us",
    "progress",
    "speed",
    "total_size",
];

/// Returns true when the line belongs to a progress block rather than to the
/// diagnostics the failure dialog needs.
fn is_progress_line(line: &str) -> bool {
    line.split_once('=')
        .is_some_and(|(key, _value)| PROGRESS_KEYS.contains(&key))
}

/// Reads lines from a pipe until it closes, forwarding each one.
fn pump_lines<R: Read>(mut reader: R, sink: &std::sync::mpsc::Sender<String>) {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 8_192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                for byte in chunk.iter().take(read) {
                    if *byte == b'\n' {
                        let line = String::from_utf8_lossy(&buffer).into_owned();
                        buffer.clear();
                        if sink.send(line.trim_end_matches('\r').to_owned()).is_err() {
                            return;
                        }
                    } else if buffer.len() < MAX_LINE_BYTES {
                        buffer.push(*byte);
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_error) => break,
        }
    }
    if !buffer.is_empty() {
        let line = String::from_utf8_lossy(&buffer).into_owned();
        let _sent = sink.send(line.trim_end_matches('\r').to_owned());
    }
}

/// Consumes lines until both pipes close; returns whether cancellation won.
fn drain(
    receiver: &Receiver<String>,
    parser: &mut ProgressParser,
    log: &mut LogTail,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(ProgressUpdate),
) -> bool {
    loop {
        if cancel.is_cancelled() {
            return true;
        }
        match receiver.recv_timeout(POLL_INTERVAL) {
            Ok(line) => match parser.push_line(&line) {
                Ok(Some(update)) => on_progress(update),
                Ok(None) => {
                    if !is_progress_line(&line) {
                        log.push(&line);
                    }
                }
                Err(_) => log.push(&line),
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{EncodeExit, run};
    use crate::cancel::CancelToken;
    use crate::progress::ProgressUpdate;

    /// Command separator of the test shell (`cmd` on Windows, `sh` elsewhere).
    const SEP: &str = if cfg!(windows) { "&" } else { ";" };

    /// Builds a shell invocation that runs `script` verbatim.
    #[cfg(windows)]
    #[expect(
        clippy::disallowed_methods,
        reason = "the loop is exercised with a shell, not with ffmpeg"
    )]
    fn shell(script: &str) -> Command {
        let mut command = Command::new("cmd");
        let _ = command.args(["/C", script]);
        command
    }

    /// Builds a shell invocation that runs `script` verbatim.
    #[cfg(not(windows))]
    #[expect(
        clippy::disallowed_methods,
        reason = "the loop is exercised with a shell, not with ffmpeg"
    )]
    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        let _ = command.args(["-c", script]);
        command
    }

    /// A process that outlives the test, on either platform.
    #[cfg(windows)]
    #[expect(
        clippy::disallowed_methods,
        reason = "the cancellation path needs a helper process, not ffmpeg"
    )]
    fn quiet_hang() -> Command {
        let mut command = Command::new("ping");
        let _ = command.args(["-n", "10", "127.0.0.1"]);
        command
    }

    /// A process that outlives the test, on either platform.
    #[cfg(not(windows))]
    #[expect(
        clippy::disallowed_methods,
        reason = "the cancellation path needs a helper process, not ffmpeg"
    )]
    fn quiet_hang() -> Command {
        let mut command = Command::new("sleep");
        let _ = command.arg("10");
        command
    }

    /// Reports `Interrupted` once, then the payload: a pipe can do this.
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

    /// Fails once with a real error, then offers data: a broken pipe followed by
    /// a read that would succeed only if the error had been retried.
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

    #[test]
    fn an_interrupted_read_is_retried_while_pumping_lines() {
        let (sender, receiver) = std::sync::mpsc::channel();
        super::pump_lines(
            InterruptedOnce {
                interrupted: false,
                payload: b"after the interruption\n",
            },
            &sender,
        );
        drop(sender);

        let lines: Vec<String> = receiver.into_iter().collect();

        assert_eq!(lines, vec!["after the interruption".to_owned()]);
    }

    #[test]
    fn a_real_read_error_stops_the_pump() {
        let (sender, receiver) = std::sync::mpsc::channel();
        super::pump_lines(
            FailingOnce {
                failed: false,
                payload: b"must not be read\n",
            },
            &sender,
        );
        drop(sender);

        let lines: Vec<String> = receiver.into_iter().collect();

        assert_eq!(lines, Vec::<String>::new());
    }

    #[test]
    fn a_final_line_without_a_newline_is_still_delivered() {
        let (sender, receiver) = std::sync::mpsc::channel();
        super::pump_lines(std::io::Cursor::new(b"no trailing newline"), &sender);
        drop(sender);

        let lines: Vec<String> = receiver.into_iter().collect();

        assert_eq!(lines, vec!["no trailing newline".to_owned()]);
    }

    /// A helper that writes `marker` after one second.
    ///
    /// PowerShell is used on Windows rather than `cmd` because `ping -n 3 … &
    /// copy NUL "<path>"` silently fails to create the file under GitHub
    /// Actions, which made the guard test pass without proving anything.
    #[expect(
        clippy::disallowed_methods,
        reason = "the Drop safety net needs a helper process, not ffmpeg"
    )]
    #[expect(unused_mut, reason = "each platform block narrows the outer binding")]
    fn writer(marker: &std::path::Path) -> Command {
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("powershell");
            let _ = command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!(
                    "Start-Sleep -Seconds 1; New-Item -ItemType File -Force -Path '{}' | Out-Null",
                    marker.display()
                ),
            ]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("sh");
            let _ = command.args(["-c", &format!("sleep 1; : > '{}'", marker.display())]);
            command
        };
        command
    }

    /// Creates a fresh directory for one marker test.
    ///
    /// The name carries the wall clock, and any leftover directory is removed
    /// first: a stale `marker.txt` from an interrupted run would make the
    /// positive control pass without the helper writing anything.
    fn marker_directory(prefix: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let directory =
            std::env::temp_dir().join(format!("{prefix}-{}-{stamp}", std::process::id()));
        let _removed = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("the temp directory is writable");
        let marker = directory.join("marker.txt");
        (directory, marker)
    }

    #[test]
    fn the_marker_writer_really_writes() {
        let (directory, marker) = marker_directory("ame-writer");

        let mut command = writer(&marker);
        let mut child = crate::process::spawn(&mut command).expect("the helper starts");
        let _status = child.wait().expect("the helper finishes");

        assert!(marker.exists(), "the helper must create the marker");
        let _removed = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn dropping_the_guard_kills_the_child_before_it_writes() {
        let (directory, marker) = marker_directory("ame-guard");

        let mut command = writer(&marker);
        let child = crate::process::spawn(&mut command).expect("the helper starts");
        {
            let _guard = super::ChildGuard::new(child);
        }

        // Wait well past the child's write deadline without sleeping: a channel
        // timeout keeps the test free of `thread::sleep`. The margin has to
        // survive a loaded CI runner, where process start-up alone can take
        // seconds.
        let (_sender, receiver) = std::sync::mpsc::channel::<()>();
        let _waited = receiver.recv_timeout(Duration::from_secs(5));

        assert!(!marker.exists(), "the killed child must not write");
        let _removed = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn an_overlong_line_is_cut_at_the_limit() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut long = vec![b'a'; super::MAX_LINE_BYTES + 100];
        long.push(b'\n');
        super::pump_lines(std::io::Cursor::new(long), &sender);
        drop(sender);

        let lines: Vec<String> = receiver.into_iter().collect();

        assert_eq!(lines.len(), 1);
        assert_eq!(lines.first().map(String::len), Some(super::MAX_LINE_BYTES));
    }

    #[test]
    fn an_argument_vector_becomes_a_command() {
        let args = vec![
            OsString::from("cmd"),
            OsString::from("/C"),
            OsString::from("exit 9"),
        ];

        let command = super::command_from_args(&args).expect("the vector has a program");

        assert!(format!("{command:?}").contains("exit 9"));
        assert!(super::command_from_args(&[]).is_none());
    }

    #[test]
    fn progress_lines_reach_the_callback_and_stay_out_of_the_log() {
        let token = CancelToken::new();
        let mut updates: Vec<ProgressUpdate> = Vec::new();
        let mut record = |update: ProgressUpdate| updates.push(update);

        let outcome = run(
            shell(&format!(
                "echo frame=12 {SEP} echo out_time_us=500000 {SEP} echo progress=continue"
            )),
            &token,
            &mut record,
        )
        .expect("the shell runs");

        assert_eq!(outcome.exit, EncodeExit::Finished(Some(0)));
        assert_eq!(updates.len(), 1);
        assert_eq!(updates.first().and_then(|update| update.frame), Some(12));
        assert_eq!(
            updates.first().and_then(ProgressUpdate::out_time_ms),
            Some(500)
        );
        assert_eq!(outcome.log.joined(), "");
    }

    #[test]
    fn ordinary_output_becomes_the_failure_log() {
        let token = CancelToken::new();
        let mut ignore = |_update: ProgressUpdate| {};

        let outcome = run(
            shell(&format!(
                "echo Stream mapping: {SEP} echo Invalid data found"
            )),
            &token,
            &mut ignore,
        )
        .expect("the shell runs");

        assert_eq!(outcome.exit, EncodeExit::Finished(Some(0)));
        assert_eq!(outcome.log.joined(), "Stream mapping:\nInvalid data found");
    }

    #[test]
    fn a_failing_encode_keeps_its_exit_code() {
        let token = CancelToken::new();
        let mut ignore = |_update: ProgressUpdate| {};

        let outcome = run(shell("exit 3"), &token, &mut ignore).expect("the shell runs");

        assert_eq!(outcome.exit, EncodeExit::Finished(Some(3)));
    }

    #[test]
    fn a_cancelled_encode_is_killed_and_reaped() {
        let token = CancelToken::new();
        token.cancel();
        let mut ignore = |_update: ProgressUpdate| {};

        let started = Instant::now();
        let outcome = run(quiet_hang(), &token, &mut ignore).expect("the helper starts");

        assert_eq!(outcome.exit, EncodeExit::Cancelled);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cancellation must not wait for the process to finish"
        );
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the spawn failure is exercised with a missing binary"
    )]
    fn a_missing_binary_is_reported_as_a_spawn_failure() {
        let token = CancelToken::new();
        let mut ignore = |_update: ProgressUpdate| {};

        let error = run(
            Command::new("ame-compression-no-such-binary"),
            &token,
            &mut ignore,
        )
        .expect_err("the binary does not exist");

        assert!(
            matches!(error, crate::error::FfmpegError::Spawn(_)),
            "{error:?}"
        );
    }
}
