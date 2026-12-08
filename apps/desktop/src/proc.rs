//! The programs the window starts for itself: git for the panels, the agent's `--version`, a subscription's usage
//! reader, curl for the update check. On Windows a bare name is found as a shell finds it, `.cmd` scripts that
//! package managers install included, and each starts without a console window: the window has no console of its
//! own, so Windows would open a new one for every command.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A command for `program`: a bare name looked up on the PATH, or a path as it is.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let program = program.as_ref();
    let found = match program.to_str() {
        Some(name) if Path::new(name).components().count() == 1 => codezal_exec::program(name, &[]),
        _ => PathBuf::from(program),
    };
    #[allow(unused_mut)]
    let mut cmd = Command::new(found);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
