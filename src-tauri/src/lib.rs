//! Tauri application shell for `AmeCompression`.

pub mod backend;
pub mod commands;

use std::path::{Path, PathBuf};

use tauri::{Manager, RunEvent};

use backend::BackendState;
use commands::AppPaths;

/// Directory the Python sidecar is started from.
///
/// Debug builds run from the repository root (that is where `backend/` lives).
/// Release builds use the directory of the executable, which Phase 4 replaces
/// with Tauri's resource directory once the backend ships beside the app; until
/// then a missing backend surfaces through `get_backend_status` instead of
/// pointing at the build machine.
fn project_root() -> Result<PathBuf, std::io::Error> {
    let anchor = if cfg!(debug_assertions) {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map(Path::to_path_buf)
    } else {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
    };
    anchor.ok_or_else(|| std::io::Error::other("cannot locate the sidecar directory"))
}

/// Runs the desktop application.
///
/// # Errors
///
/// Returns an error when the Tauri context cannot be built.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(BackendState::new())
        .setup(|app| {
            let root = project_root()?;
            let state = app.state::<BackendState>();
            if !app.manage(AppPaths { root: root.clone() }) {
                return Err(std::io::Error::other("AppPaths was already managed").into());
            }
            let config = ame_core::shell::runtime_config(cfg!(debug_assertions));
            if let Err(message) = state.start(root.as_path(), config) {
                // The message is stored in `BackendState` and returned by
                // `get_backend_status`; the window still opens so the UI can
                // explain the failure instead of the app dying before it draws.
                drop(message);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_api_url,
            commands::get_backend_status,
            commands::restart_backend,
            commands::select_file,
            commands::select_files,
            commands::send_notification,
            commands::set_theme_color
        ])
        .build(tauri::generate_context!())?;
    app.run(|handle, event| {
        if matches!(event, RunEvent::Exit) {
            handle.state::<BackendState>().stop();
        }
    });
    Ok(())
}
