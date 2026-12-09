//! Tauri application shell for `AmeCompression`.

pub mod analysis;
pub mod commands;
pub mod ffmpeg;
pub mod jobs;
pub mod probe;
pub mod settings;

use std::path::{Path, PathBuf};

use tauri::Manager;

use commands::AppPaths;

/// How long the shell waits for its encoders to stop before it exits anyway.
///
/// Cancelling trips the worker's token, and the encoder kills and reaps the
/// child within a poll interval (50 ms), so this is only a guard against a
/// wedged process — not a normal wait.
const SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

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
        .setup(|app| {
            let root = project_root()?;
            if let Ok(resources) = app.path().resource_dir() {
                ffmpeg::remember_resource_dir(resources);
            }
            if !app.manage(AppPaths { root }) {
                return Err(std::io::Error::other("AppPaths was already managed").into());
            }
            // Phase 2 wiring: the queue and its workers are ready, but the
            // window still posts jobs through Flask until Phase 3 switches it
            // over. The encoder path is a plain name until Phase 4 bundles it.
            // Slots and deadline come from the same `settings.json` the Flask
            // tree writes; a missing or malformed file falls back to the
            // defaults instead of stopping the window.
            let settings = jobs::JobSettings::default_path()
                .map_or_else(jobs::JobSettings::default, |path| {
                    jobs::JobSettings::load(&path)
                });
            let slots = settings.max_concurrent;
            let jobs = jobs::AppJobs::new(
                ffmpeg::tool_path(ffmpeg::FFMPEG),
                std::sync::Arc::new(app.handle().clone()),
                slots,
                settings.deadline,
            );
            jobs.start_workers(slots);
            if !app.manage(jobs) {
                return Err(std::io::Error::other("AppJobs was already managed").into());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::select_file,
            commands::select_files,
            commands::send_notification,
            commands::set_theme_color,
            jobs::enqueue_video,
            jobs::enqueue_audio,
            jobs::cancel_job,
            jobs::list_jobs,
            jobs::worker_error,
            probe::probe_media,
            probe::output_path_for,
            probe::analyze_volume,
            analysis::analyze_quality,
            analysis::analyze_audio_quality,
            settings::settings_load,
            settings::settings_save
        ])
        .build(tauri::generate_context!())?;
    app.run(|handle, event| {
        // Closing the window while an encode runs used to leave `ffmpeg.exe`
        // behind: the shell exits, and the child keeps writing into a file
        // nobody will ever see finished (#400). Cancel every job first and give
        // the workers a bounded moment to kill and reap their child, then let
        // the exit through.
        if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
            // `code` is `Some` only for `AppHandle::exit`, which is the call
            // below: that one must not be prevented again.
            if code.is_some() {
                return;
            }
            let Some(jobs) = handle.try_state::<jobs::AppJobs>() else {
                return;
            };
            if jobs.shutdown() == 0 {
                return;
            }
            api.prevent_exit();
            drop(jobs);
            let handle = handle.clone();
            std::thread::spawn(move || {
                if let Some(jobs) = handle.try_state::<jobs::AppJobs>() {
                    let _drained = jobs.wait_idle(SHUTDOWN_WAIT);
                }
                handle.exit(0);
            });
        }
    });
    Ok(())
}
