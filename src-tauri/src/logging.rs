//! Writes the shell's log beside the settings, so a bug report can carry one file.
//!
//! The window used to leave nothing behind: `%APPDATA%\AmeCompression` held only
//! `settings.json`, so "what happened before it closed" was unknowable (#402).
//! Lines go to `%LOCALAPPDATA%\AmeCompression\logs\app-<date>.log`, one file per
//! day, keeping a week.

use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use log::{Level, LevelFilter, Log, Metadata, Record};
use parking_lot::Mutex;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Daily files kept before the oldest is removed.
const KEEP_FILES: usize = 7;

/// File handle of the day's log; `None` until [`init`] succeeds.
static FILE: Mutex<Option<File>> = Mutex::new(None);

/// The sink handed to [`log::set_logger`].
static SINK: Sink = Sink;

/// Receives records from the `log` facade and writes them to [`FILE`].
#[derive(Debug)]
struct Sink;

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
    *FILE.lock() = Some(file);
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

/// Today's date as `YYYY-MM-DD`.
///
/// UTC is used so that a daylight-saving change cannot make two days share a
/// file name or skip one.
fn today() -> String {
    let now = OffsetDateTime::now_utc();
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
    let mut logs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("app-"))
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("log"))
        })
        .collect();
    logs.sort_unstable();
    let excess = logs.len().saturating_sub(KEEP_FILES);
    for path in logs.into_iter().take(excess) {
        let _removed = fs::remove_file(path);
    }
}

impl Log for Sink {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // Format before taking the lock: the guard then covers only the write.
        let stamp = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_error| "unknown-time".to_owned());
        let line = format!(
            "{stamp} {:<5} {}: {}",
            record.level(),
            record.target(),
            record.args()
        );
        let mut guard = FILE.lock();
        if let Some(file) = guard.as_mut() {
            let _written = writeln!(file, "{line}");
            let _flushed = file.flush();
        }
    }

    fn flush(&self) {
        let mut guard = FILE.lock();
        if let Some(file) = guard.as_mut() {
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

    /// Keeps the newest week of daily files and leaves everything else alone.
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
