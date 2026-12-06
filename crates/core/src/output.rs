//! Output naming, mirroring `backend/video.py` until the Python tree is gone.
//!
//! The rule is deliberately conservative: a default name never overwrites an
//! existing file, because two inputs that share a stem (`clip.mp4` and
//! `clip.webm`) both resolve to `clip_compressed.mp4`, and that name may itself
//! be another input.

use std::path::{Path, PathBuf};

/// The Python tree gives up here rather than looping forever.
pub const MAX_ATTEMPTS: u32 = 1000;

/// Builds `<stem>_compressed.<container>` next to the input, finding the first
/// free name according to `taken`.
///
/// `taken` reports whether a path already exists; passing a closure keeps this
/// function free of I/O so the naming rules can be tested directly.
#[must_use]
pub fn default_output_path(
    input: &Path,
    container: &str,
    taken: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let parent = input.parent().unwrap_or_else(|| Path::new(""));
    let stem = input.file_stem().map_or_else(
        || "output".to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    let suffix = format!(".{container}");
    let base = parent.join(format!("{stem}_compressed{suffix}"));
    if !taken(&base) {
        return Some(base);
    }
    for counter in 2..=MAX_ATTEMPTS {
        let candidate = parent.join(format!("{stem}_compressed_{counter}{suffix}"));
        if !taken(&candidate) {
            return Some(candidate);
        }
    }
    // Every candidate was taken. Returning a name here would overwrite an
    // existing file (the encoder runs with `-y`), so the caller must fail.
    None
}

#[cfg(test)]
mod tests {
    use super::default_output_path;
    use std::path::{Path, PathBuf};

    fn never(_path: &Path) -> bool {
        false
    }

    #[test]
    fn the_default_name_appends_compressed() {
        let path = default_output_path(Path::new("/tmp/clip.mp4"), "mkv", never);
        assert_eq!(path, Some(PathBuf::from("/tmp/clip_compressed.mkv")));
    }

    #[test]
    fn a_taken_name_gets_a_counter() {
        let taken = |path: &Path| path.ends_with("clip_compressed.mkv");
        let path = default_output_path(Path::new("/tmp/clip.mp4"), "mkv", taken);
        assert_eq!(path, Some(PathBuf::from("/tmp/clip_compressed_2.mkv")));
    }

    #[test]
    fn the_first_two_counters_can_both_be_taken() {
        let taken = |path: &Path| {
            path.ends_with("clip_compressed.mkv") || path.ends_with("clip_compressed_2.mkv")
        };
        let path = default_output_path(Path::new("/tmp/clip.webm"), "mkv", taken);
        assert_eq!(path, Some(PathBuf::from("/tmp/clip_compressed_3.mkv")));
    }

    #[test]
    fn every_name_taken_reports_failure() {
        let path = default_output_path(Path::new("/tmp/clip.mp4"), "mkv", |_| true);
        assert_eq!(path, None, "an overwrite must never be offered");
    }

    #[test]
    fn an_input_without_a_parent_stays_relative() {
        let path = default_output_path(Path::new("clip.mp4"), "mp4", never);
        assert_eq!(path, Some(PathBuf::from("clip_compressed.mp4")));
    }
}
