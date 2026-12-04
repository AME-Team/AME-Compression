//! Rules the desktop shell needs before the backend is reachable.
//!
//! The only filesystem access is the existence check for the project
//! virtualenv; everything else is a pure calculation, so the rules are covered
//! by the core test suite even though the Tauri shell cannot run on the runner.

use std::path::{Path, PathBuf};

/// Name of the configuration the Python backend must load.
///
/// Debug builds talk to the development configuration, release builds to the
/// production one; the backend maps these names to its own settings.
#[must_use]
pub const fn runtime_config(debug: bool) -> &'static str {
    if debug { "dev" } else { "prod" }
}

/// Path the project virtualenv interpreter has inside `project_root`.
///
/// The layout is the Windows one (`.venv\Scripts\python.exe`) because the
/// desktop application ships for Windows x64 only.
#[must_use]
pub fn venv_python(project_root: &Path) -> PathBuf {
    project_root
        .join(".venv")
        .join("Scripts")
        .join("python.exe")
}

/// Interpreter used to start the sidecar: the virtualenv one when it exists,
/// otherwise whatever `python` resolves to on `PATH`.
#[must_use]
pub fn python_executable(project_root: &Path) -> PathBuf {
    let candidate = venv_python(project_root);
    if candidate.is_file() {
        candidate
    } else {
        PathBuf::from("python")
    }
}

#[cfg(test)]
mod tests {
    use super::{python_executable, runtime_config, venv_python};
    use std::path::{Path, PathBuf};

    #[test]
    fn debug_builds_use_the_development_configuration() {
        assert_eq!(runtime_config(true), "dev");
    }

    #[test]
    fn release_builds_use_the_production_configuration() {
        assert_eq!(runtime_config(false), "prod");
    }

    #[test]
    fn the_virtualenv_interpreter_sits_under_scripts() {
        let expected = Path::new("project")
            .join(".venv")
            .join("Scripts")
            .join("python.exe");
        assert_eq!(venv_python(Path::new("project")), expected);
    }

    #[test]
    fn a_missing_virtualenv_falls_back_to_path_python() {
        let empty = Path::new("does-not-exist-ame-core-test");
        assert_eq!(python_executable(empty), PathBuf::from("python"));
    }
}
