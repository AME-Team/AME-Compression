//! Finding `FFmpeg` and `ffprobe`.
//!
//! The installers ship both binaries as resources, but a developer running the
//! app from a checkout usually has them on `PATH` instead. One resolver keeps
//! the encoder and the probes pointing at the same pair.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Name of the encoder binary.
pub const FFMPEG: &str = "ffmpeg";

/// Name of the probe binary.
pub const FFPROBE: &str = "ffprobe";

/// Resource directory of the running install, set once during setup.
static RESOURCE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Records where the installer put the bundled binaries.
pub fn remember_resource_dir(dir: PathBuf) {
    drop(RESOURCE_DIR.set(dir));
}

/// Resolves `tool` to an executable path.
///
/// Order: `AME_FFMPEG_DIR`, the bundled copy in the resource directory, the
/// executable's own directory, then the bare name so the shell's `PATH`
/// decides. Returns the bare name when nothing is found, which makes the
/// failure message name the missing tool.
#[must_use]
pub fn tool_path(tool: &str) -> PathBuf {
    let file = exe_name(tool);
    let candidates = std::env::var_os("AME_FFMPEG_DIR")
        .map(PathBuf::from)
        .into_iter()
        .chain(RESOURCE_DIR.get().cloned())
        .chain(exe_dir());
    for dir in candidates {
        let candidate = dir.join(&file);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(tool)
}

/// Resolves `tool` to a string the command builders accept.
#[must_use]
pub fn tool_command(tool: &str) -> String {
    tool_path(tool).to_string_lossy().into_owned()
}

/// Platform-specific file name of the tool.
fn exe_name(tool: &str) -> String {
    if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_owned()
    }
}

/// Directory the running executable lives in.
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{FFMPEG, exe_name, tool_path};

    #[test]
    fn a_missing_tool_falls_back_to_its_name() {
        // No install ships these, so the resolver must not invent a path.
        assert_eq!(
            tool_path("definitely-not-a-real-tool"),
            Path::new("definitely-not-a-real-tool")
        );
    }

    #[test]
    fn the_encoder_name_is_stable() {
        assert_eq!(FFMPEG, "ffmpeg");
        assert!(exe_name(FFMPEG).starts_with("ffmpeg"));
    }
}
