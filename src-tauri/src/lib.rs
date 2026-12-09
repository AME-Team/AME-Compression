//! Tauri application shell for `AmeCompression`.

pub mod analysis;
pub mod commands;
pub mod ffmpeg;
pub mod jobs;
pub mod logging;
pub mod probe;
pub mod settings;

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

use commands::AppPaths;

/// How long the shell waits for its encoders to stop before it exits anyway.
///
/// Cancelling trips the worker's token, and the encoder kills and reaps the
/// child within a poll interval (50 ms), so this is only a guard against a
/// wedged process — not a normal wait.
const SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// How long the exit watchdog waits for the event loop before forcing the
/// process down, so a wedged teardown cannot leave the app running.
const FORCE_EXIT_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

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
    if let Some(path) = logging::init() {
        log::info!(
            "start: {} {} (log {})",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION"),
            path.display()
        );
    }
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
    app.run(on_run_event);
    Ok(())
}

/// Stops running encoders before the shell exits.
fn on_run_event(handle: &AppHandle, event: tauri::RunEvent) {
    let tauri::RunEvent::ExitRequested { api, code, .. } = event else {
        return;
    };
    // `code` is `Some` only for `AppHandle::exit`, which is the call inside
    // `spawn_shutdown`: that one must not be prevented again.
    if code.is_some() {
        return;
    }
    let Some(jobs) = handle.try_state::<jobs::AppJobs>() else {
        log::info!("shutdown: window closed, no job state");
        return;
    };
    let cancelled = jobs.shutdown();
    log::info!("shutdown: window closed, cancelled {cancelled} job(s)");
    if cancelled == 0 {
        return;
    }
    api.prevent_exit();
    spawn_shutdown(handle.clone());
}

/// Waits up to [`SHUTDOWN_WAIT`] for the cancelled encoders to kill and reap
/// their child, then lets the exit through.
///
/// Closing the window while an encode ran used to leave `ffmpeg.exe` behind: the
/// shell exited and the child kept writing into a file nobody would finish
/// (#400).
fn spawn_shutdown(handle: AppHandle) {
    let _shutdown = std::thread::spawn(move || {
        let drained = handle
            .try_state::<jobs::AppJobs>()
            .is_none_or(|jobs| jobs.wait_idle(SHUTDOWN_WAIT));
        log::info!("shutdown: complete (drained: {drained})");
        handle.exit(0);
        // If the event loop still refuses to leave, the user keeps a window-less
        // process in Task Manager (#402, 1 in 4 closes). A park is used instead
        // of a sleep because the gate bans `thread::sleep`.
        std::thread::park_timeout(FORCE_EXIT_AFTER);
        log::warn!("shutdown: event loop did not exit, terminating the process");
        #[expect(
            clippy::exit,
            reason = "a window-less process left in Task Manager is the bug this guards against (#402)"
        )]
        std::process::exit(0);
    });
}
