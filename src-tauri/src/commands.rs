//! Tauri commands that replace the Electron IPC handlers.

use std::path::PathBuf;

use serde::Serialize;
use tauri::window::Color;
use tauri::{AppHandle, Manager, State, Theme, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;

use crate::backend::{API_PORT, API_URL, BackendState};

/// Project root the Python sidecar runs in.
#[derive(Debug, Clone)]
pub struct AppPaths {
    /// Directory that contains the `backend` package.
    pub root: PathBuf,
}

/// Backend status returned to the renderer.
#[derive(Debug, Clone, Serialize)]
pub struct BackendStatus {
    /// Whether the child process is alive.
    pub running: bool,
    /// Whether the API port answers a connection.
    pub healthy: bool,
    /// Port the backend listens on.
    pub port: u16,
    /// Last start error, if the most recent start failed.
    pub error: Option<String>,
}

/// File extensions offered by the media picker.
const MEDIA_EXTENSIONS: &[&str] = &["mp4", "mkv", "avi", "mov", "mp3", "wav", "flac", "m4a"];

/// Returns the API base URL used by the renderer.
#[tauri::command]
#[must_use]
pub const fn get_api_url() -> &'static str {
    API_URL
}

/// Returns the current backend status.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
#[must_use]
pub async fn get_backend_status(app: AppHandle) -> BackendStatus {
    let (running, error) = {
        let state = app.state::<BackendState>();
        (state.running(), state.last_error())
    };
    // The TCP probe blocks for up to HEALTH_TIMEOUT, so it must not run on the
    // UI thread that owns a synchronous command.
    let healthy = tauri::async_runtime::spawn_blocking(BackendState::healthy)
        .await
        .unwrap_or(false);
    BackendStatus {
        running,
        healthy,
        port: API_PORT,
        error,
    }
}

/// Stops and restarts the Python backend.
///
/// # Errors
///
/// Returns a user-facing message when the process cannot be spawned.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn restart_backend(app: AppHandle, state: State<'_, BackendState>) -> Result<(), String> {
    let paths = app.state::<AppPaths>();
    state.stop();
    state.start(paths.root.as_path(), runtime_config())
}

/// Returns the backend configuration name for this build.
const fn runtime_config() -> &'static str {
    if cfg!(debug_assertions) {
        "dev"
    } else {
        "prod"
    }
}

/// File filters for the media picker.
fn media_filters(app: &AppHandle) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    app.dialog()
        .file()
        .add_filter("Media Files", MEDIA_EXTENSIONS)
        .add_filter("All Files", &["*"])
}

/// Opens a single-file picker and returns the chosen path.
///
/// # Errors
///
/// Returns a message when the dialog cannot be shown.
#[tauri::command]
pub async fn select_file(app: AppHandle) -> Result<Option<String>, String> {
    let picked =
        tauri::async_runtime::spawn_blocking(move || media_filters(&app).blocking_pick_file())
            .await
            .map_err(|error| error.to_string())?;
    Ok(picked
        .and_then(|file| file.into_path().ok())
        .map(|path| path.to_string_lossy().into_owned()))
}

/// Opens a multi-file picker and returns the chosen paths.
///
/// # Errors
///
/// Returns a message when the dialog cannot be shown.
#[tauri::command]
pub async fn select_files(app: AppHandle) -> Result<Option<Vec<String>>, String> {
    let picked =
        tauri::async_runtime::spawn_blocking(move || media_filters(&app).blocking_pick_files())
            .await
            .map_err(|error| error.to_string())?;
    Ok(picked.map(|files| {
        files
            .into_iter()
            .filter_map(|file| file.into_path().ok())
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }))
}

/// Shows a desktop notification.
///
/// # Errors
///
/// Returns a message when the notification cannot be shown.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn send_notification(app: AppHandle, title: String, body: String) -> Result<(), String> {
    app.notification()
        .builder()
        .title(title)
        .body(body)
        .show()
        .map_err(|error| error.to_string())
}

/// Updates the window background to match the renderer theme.
///
/// # Errors
///
/// Returns a message when the window is gone.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn set_theme_color(window: WebviewWindow, mode: &str) -> Result<(), String> {
    let dark = match mode {
        "dark" => true,
        "system" => matches!(window.theme(), Ok(Theme::Dark)),
        _ => false,
    };
    let color = if dark {
        Color(17, 24, 39, 255)
    } else {
        Color(249, 250, 251, 255)
    };
    window
        .set_background_color(Some(color))
        .map_err(|error| error.to_string())
}
