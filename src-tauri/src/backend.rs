//! Python backend sidecar for the Phase 1 shell.
//!
//! Phase 1 keeps the Flask backend: the Tauri process launches it as a child
//! process and exposes its status to the renderer. Phase 4 replaces this module
//! with the native Rust command layer and deletes the Python package.

use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ame_core::shell::python_executable;
use parking_lot::Mutex;

/// Port the Flask backend listens on.
pub const API_PORT: u16 = 5_000;

/// Base URL the renderer uses for API calls.
pub const API_URL: &str = "http://127.0.0.1:5000/api";

/// How long the health probe waits for the loopback port.
const HEALTH_TIMEOUT: Duration = Duration::from_millis(300);

/// Keeps the Python console window hidden inside the GUI application.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Child process handle shared between the Tauri commands.
#[derive(Debug, Default)]
pub struct BackendState {
    /// The running Python process, if one was started.
    child: Mutex<Option<Child>>,
    /// Last start/stop error, surfaced in the status response.
    last_error: Mutex<Option<String>>,
}

impl BackendState {
    /// Creates an empty state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts `python -m backend` in `project_root` unless it already runs.
    ///
    /// # Errors
    ///
    /// Returns a user-facing message when the process cannot be spawned. The
    /// message is stored in the state as well, so the UI can display it.
    #[expect(
        clippy::disallowed_methods,
        reason = "the Phase 1 Python sidecar is launched here until Phase 4 removes it"
    )]
    pub fn start(&self, project_root: &Path, config: &str) -> Result<(), String> {
        let mut child_slot = self.child.lock();
        if child_slot
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
        {
            return Ok(());
        }
        let python = python_executable(project_root);
        let port = API_PORT.to_string();
        let spawned = Command::new(&python)
            .args(["-m", "backend", "--port", port.as_str(), "--config", config])
            .current_dir(project_root)
            .env("PYTHONUNBUFFERED", "1")
            // The window encodes video through the native queue now, so the
            // sidecar must refuse the old route instead of opening a second
            // path (`jobs.py` answers 410 when this is set).
            .env("AME_NATIVE_JOBS", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        let outcome = match spawned {
            Ok(child) => {
                *child_slot = Some(child);
                *self.last_error.lock() = None;
                Ok(())
            }
            Err(error) => {
                let message = format!(
                    "バックエンドを起動できませんでした（{error}）。Python のインストールを確認してください。"
                );
                *self.last_error.lock() = Some(message.clone());
                Err(message)
            }
        };
        drop(child_slot);
        outcome
    }

    /// Stops the child process and every process it spawned.
    ///
    /// The Python backend starts `FFmpeg`; killing only the direct child leaves
    /// those encoders running, so the whole tree is terminated instead.
    pub fn stop(&self) {
        let running_child = self.child.lock().take();
        if let Some(mut child) = running_child {
            if !terminate_tree(child.id())
                && let Err(error) = child.kill()
            {
                *self.last_error.lock() =
                    Some(format!("バックエンドを停止できませんでした（{error}）。"));
            }
            if let Err(error) = child.wait() {
                *self.last_error.lock() = Some(format!(
                    "バックエンドの終了を確認できませんでした（{error}）。"
                ));
            }
        }
    }

    /// Whether the child process is still alive.
    #[must_use]
    pub fn running(&self) -> bool {
        let mut guard = self.child.lock();
        guard
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    /// Whether the loopback API port accepts a connection.
    #[must_use]
    pub fn healthy() -> bool {
        let address = format!("127.0.0.1:{API_PORT}");
        match address.parse::<SocketAddr>() {
            Ok(socket) => TcpStream::connect_timeout(&socket, HEALTH_TIMEOUT).is_ok(),
            Err(_error) => false,
        }
    }

    /// Last start error, if the most recent start failed.
    #[must_use]
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }
}

/// Ends the Python process and the `FFmpeg` processes it started.
///
/// Returns `false` when `taskkill` itself could not run, so the caller can fall
/// back to `Child::kill` instead of waiting forever on a survivor.
#[expect(
    clippy::disallowed_methods,
    reason = "taskkill /T is the only way to end the whole sidecar process tree"
)]
fn terminate_tree(pid: u32) -> bool {
    let pid_argument = pid.to_string();
    let outcome = Command::new("taskkill")
        .args(["/PID", pid_argument.as_str(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    matches!(outcome, Ok(status) if status.success())
}
