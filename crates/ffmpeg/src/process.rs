//! Process spawning shared by the probe runner and the encoder.
//!
//! The shell is a GUI process: starting a console binary would flash a window
//! on every invocation, so every spawn goes through this helper. Keeping the
//! flag in one place means the encoder cannot accidentally omit it.
//!
//! The `cfg(windows)` split exists only for the console flag itself: the Linux
//! development machine has to compile and test this crate, and hiding a window
//! is meaningless there. No other OS-specific behaviour is added.

use std::io;
use std::process::{Child, Command};

/// Starts `command` without a console window.
#[expect(
    clippy::redundant_pub_crate,
    reason = "the encoder and the probe runner both spawn through this helper"
)]
pub(crate) fn spawn(command: &mut Command) -> io::Result<Child> {
    #[cfg(windows)]
    hide_console(command);
    command.spawn()
}

/// Applies `CREATE_NO_WINDOW` so a GUI shell never flashes a console.
#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;

    /// `CREATE_NO_WINDOW` from the Windows process creation flags.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let _ = command.creation_flags(CREATE_NO_WINDOW);
}
