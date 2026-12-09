//! Writes the shell's log beside the settings, so a bug report can carry one file.
//!
//! The window used to leave nothing behind: `%APPDATA%\AmeCompression` held only
//! `settings.json`, so "what happened before it closed" was unknowable (#402).
//! Lines go to `%LOCALAPPDATA%\AmeCompression\logs\app-<date>.log`, one file per
//! day, keeping a week.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use log::{Level, LevelFilter, Log, Metadata, Record};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

/// Daily files kept before the oldest is removed.
const KEEP_FILES: usize = 7;

/// File handle of the day's log; `None` until [`init`] succeeds.
static FILE: Mutex<Option<File>> = Mutex::new(None);

/// Path of the day's log, for the startup line.
static PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The sink handed to [`log::set_logger`].
struct Sink;

static SINK: Sink = Sink;

/// Starts logging and returns the file being written.
///
/// Logging is best effort: a read-only `%LOCALAPPDATA%` must not stop the app
/// from starting, so every failure here yields `None` instead of an error.
#[must_use]
pub fn init() -> Option<PathBuf> {
    let dir = log_dir()?;
    if fs::create_dir_all(&dir).is_err() {
        return None;
    }
    prune(&dir);
    let path = dir.join(format!("app-{}.log", today()));
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    *lock(&FILE)? = Some(file);
    *lock(&PATH)? = Some(path.clone());
    log::set_logger(&SINK).ok()?;
    log::set_max_level(LevelFilter::Info);
    Some(path)
}

/// Directory that holds the log files.
fn log_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)?;
    Some(base.join("AmeCompression").join("logs"))
}

/// Today's date in the local timezone, as `YYYY-MM-DD`.
fn today() -> String {
    let now = OffsetDateTime::now_local()
        .unwrap_or_else(|_error| OffsetDateTime::now_utc().to_offset(UtcOffset::UTC));
    format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    )
}

/// Removes daily files beyond [`KEEP_FILES`], oldest first.
fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            name.starts_with("app-") && Path::new(name).extension() == Some(OsStr::new("log"))
        })
        .collect();
    names.sort_unstable();
    let excess = names.len().saturating_sub(KEEP_FILES);
    for name in names.into_iter().take(excess) {
        let _removed = fs::remove_file(dir.join(name));
    }
}

/// Locks a static, treating poisoning as "logging is off".
fn lock<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    mutex.lock().ok()
}

impl Log for Sink {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let Some(mut guard) = lock(&FILE) else {
            return;
        };
        let Some(file) = guard.as_mut() else {
            return;
        };
        let stamp = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_error| "unknown-time".to_owned());
        let _written = writeln!(
            file,
            "{stamp} {:<5} {}: {}",
            record.level(),
            record.target(),
            record.args()
        );
        let _flushed = file.flush();
    }

    fn flush(&self) {
        if let Some(mut guard) = lock(&FILE)
            && let Some(file) = guard.as_mut()
        {
            let _flushed = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::prune;

    /// A directory no other test uses: `cargo test` shares one process.
    fn temp_dir(name: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ame-log-{name}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the fixture directory is writable");
        dir
    }

    #[test]
    fn pruning_keeps_the_newest_week() {
        let dir = temp_dir("prune");
        let names = [
            "app-2020-01-01.log",
            "app-2020-01-02.log",
            "app-2020-01-03.log",
            "app-2020-01-04.log",
            "app-2020-01-05.log",
            "app-2020-01-06.log",
            "app-2020-01-07.log",
            "app-2020-01-08.log",
        ];
        for name in names {
            std::fs::write(dir.join(name), b"line").expect("the fixture is writable");
        }
        std::fs::write(dir.join("settings.json"), b"{}").expect("unrelated files stay");

        prune(&dir);

        assert!(
            !dir.join("app-2020-01-01.log").exists(),
            "oldest is removed"
        );
        assert!(dir.join("app-2020-01-08.log").exists(), "newest is kept");
        assert!(
            dir.join("settings.json").exists(),
            "only app-*.log is pruned"
        );

        std::fs::remove_dir_all(&dir).expect("the fixture is cleaned up");
    }
}
