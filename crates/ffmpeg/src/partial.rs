//! Deletes the file an interrupted encode left behind.
//!
//! A cancelled or failed run used to leave a truncated `*_compressed.mp4` under
//! the name the window would have used for a finished job (#401): the user sees
//! a file that looks like a result and fails to play. The guard owns that
//! cleanup so every early return — a cancel, a non-zero exit, a panic in the
//! progress callback — removes it.
//!
//! The guard starts disarmed. It is armed only once the encoder is about to
//! write, because the output name is reserved before an encode starts and a
//! validation failure never creates a file; deleting something this process
//! never wrote would be data loss.

use std::path::{Path, PathBuf};

/// Removes a partially written output unless the encode finished.
#[derive(Debug)]
pub struct PartialOutput {
    /// The file the encode writes.
    path: PathBuf,
    /// Whether `Drop` still has to delete it.
    armed: bool,
}

impl PartialOutput {
    /// Tracks `path`, without arming the cleanup yet.
    #[must_use]
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            armed: false,
        }
    }

    /// Arms the cleanup, called right before the encoder's first write.
    pub const fn arm(&mut self) {
        self.armed = true;
    }

    /// Keeps the file: the encode produced a complete output.
    pub const fn keep(&mut self) {
        self.armed = false;
    }

    /// The path this guard watches.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PartialOutput {
    fn drop(&mut self) {
        if self.armed {
            // A missing file is the normal case for a cancel that landed before
            // FFmpeg created it, so the error is deliberately ignored.
            let _removed = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::PartialOutput;

    /// A path no other test uses: `cargo test` shares one process.
    fn temp_path(name: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "ame-partial-{name}-{}-{stamp}.mp4",
            std::process::id()
        ))
    }

    #[test]
    fn a_disarmed_guard_leaves_the_file_alone() {
        let path = temp_path("disarmed");
        std::fs::write(&path, b"keep me").expect("the fixture is writable");

        drop(PartialOutput::new(&path));

        assert!(
            path.exists(),
            "a validation failure must not delete anything"
        );
        let _removed = std::fs::remove_file(&path);
    }

    #[test]
    fn an_armed_guard_deletes_the_partial_output() {
        let path = temp_path("armed");
        std::fs::write(&path, b"truncated").expect("the fixture is writable");
        let mut guard = PartialOutput::new(&path);
        guard.arm();

        drop(guard);

        assert!(!path.exists(), "a cancelled run leaves no file behind");
    }

    #[test]
    fn keeping_the_file_disarms_the_cleanup() {
        let path = temp_path("kept");
        std::fs::write(&path, b"finished").expect("the fixture is writable");
        // The cleanup runs in `Drop`, so the guard has to leave scope before the
        // file is checked: asserting while it is alive would pass even if
        // `keep` did nothing.
        {
            let mut guard = PartialOutput::new(&path);
            guard.arm();
            assert_eq!(guard.path(), path.as_path(), "the guard names its file");

            guard.keep();
        }

        assert!(path.exists(), "a completed encode keeps its output");
        let _removed = std::fs::remove_file(&path);
    }
}
