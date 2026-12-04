//! Tauri application shell for `AmeCompression`.

pub mod backend;
pub mod commands;

use tauri::{Manager, RunEvent};

use backend::BackendState;
use commands::AppPaths;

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
            let root = std::env::current_dir()?;
            let state = app.state::<BackendState>();
            if !app.manage(AppPaths { root: root.clone() }) {
                return Err(std::io::Error::other("AppPaths was already managed").into());
            }
            let config = if cfg!(debug_assertions) {
                "dev"
            } else {
                "prod"
            };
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
