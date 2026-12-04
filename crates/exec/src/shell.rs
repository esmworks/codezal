//! The shell commands run in.
//!
//! Commands are always run by bash, also on Windows: the checks that decide what a command may do unasked (the
//! simple commands "always" remembers, the `rm` targets that need a question) read POSIX shell syntax, and would
//! let a PowerShell or cmd command through unread. On Windows that bash is the one Git for Windows installs.

use std::path::PathBuf;

/// The bash that runs commands, or why there is none.
#[cfg(not(windows))]
pub fn shell() -> Result<PathBuf, String> {
    Ok(PathBuf::from(
        if std::path::Path::new("/bin/bash").exists() {
            "/bin/bash"
        } else {
            "/bin/sh"
        },
    ))
}

/// The bash that runs commands, or why there is none.
#[cfg(windows)]
pub fn shell() -> Result<PathBuf, String> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(git_bash).clone().ok_or_else(|| {
        "No bash found. Codezal runs commands with the bash of Git for Windows: install it from \
         https://git-scm.com/download/win, or set CODEZAL_GIT_BASH_PATH to its bash.exe."
            .to_string()
    })
}

/// Git for Windows' bash: the one named by `CODEZAL_GIT_BASH_PATH`, the one next to the `git` on `PATH`, or one
/// in a usual install folder. A `bash.exe` found on `PATH` by itself is not taken: in System32 it starts WSL,
/// which sees another file system.
#[cfg(windows)]
fn git_bash() -> Option<PathBuf> {
    use std::path::Path;
    if let Some(p) = std::env::var_os("CODEZAL_GIT_BASH_PATH").map(PathBuf::from) {
        return p.is_file().then_some(p);
    }
    // git.exe is in `<root>\cmd`, `<root>\bin` or `<root>\mingw64\bin`; bash.exe in `<root>\bin`.
    let next_to_git = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|d| d.join("git.exe"))
            .find(|g| g.is_file())
            .and_then(|git| {
                git.ancestors()
                    .skip(2)
                    .take(2)
                    .map(|root| root.join("bin").join("bash.exe"))
                    .find(|b| b.is_file())
            })
    });
    let installed = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(|v| std::env::var_os(v).map(|d| Path::new(&d).join("Git")))
        .chain(std::env::var_os("LOCALAPPDATA").map(|d| Path::new(&d).join("Programs").join("Git")))
        .map(|root| root.join("bin").join("bash.exe"))
        .find(|b| b.is_file());
    next_to_git.or(installed)
}

/// The program a command name starts. On Windows a bare name such as `npx` is looked up on `PATH` with the
/// extensions `PATHEXT` lists: starting a process by name finds only `.exe` files, and many tools installed with
/// a package manager are `.cmd` scripts.
pub fn program(name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let bare = std::path::Path::new(name);
        if bare.extension().is_none() && bare.components().count() == 1 {
            let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            let found = std::env::var_os("PATH").and_then(|path| {
                std::env::split_paths(&path).find_map(|dir| {
                    exts.split(';')
                        .filter(|e| !e.is_empty())
                        .map(|e| dir.join(format!("{name}{e}")))
                        .find(|p| p.is_file())
                })
            });
            if let Some(p) = found {
                return p;
            }
        }
    }
    PathBuf::from(name)
}

/// A path as the system reads it. Git for Windows' bash writes drive `C:` as `/c`, which Windows would read as
/// the folder `c` at the top of the current drive. Elsewhere the path is unchanged.
pub fn native_path(path: &str) -> PathBuf {
    if cfg!(windows) {
        if let Some(p) = msys_drive(path) {
            return PathBuf::from(p);
        }
    }
    PathBuf::from(path)
}

/// `/c/x` as `C:/x`; `None` for a path that does not start with a drive written that way.
fn msys_drive(path: &str) -> Option<String> {
    let b = path.as_bytes();
    (b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/'))
        .then(|| {
            format!(
                "{}:/{}",
                b[1].to_ascii_uppercase() as char,
                path[2..].trim_start_matches('/')
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_bash_drive_path_as_a_drive() {
        assert_eq!(msys_drive("/c/Users/x").as_deref(), Some("C:/Users/x"));
        assert_eq!(msys_drive("/d").as_deref(), Some("D:/"));
        for other in ["/cx/y", "/usr/bin", "c/x", "/", "C:/x", "/1/x"] {
            assert_eq!(msys_drive(other), None, "{other}");
        }
    }
}
