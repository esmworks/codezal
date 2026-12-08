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

/// The program a command name starts, for a process that will run with `env`. On Windows a bare name such as
/// `npx` is looked up on that environment's `Path` with the extensions `PATHEXT` lists: starting a process by
/// name finds only `.exe` files, and many tools installed with a package manager are `.cmd` scripts.
pub fn program(name: &str, env: &[(String, String)]) -> PathBuf {
    #[cfg(windows)]
    {
        // Windows reads variable names without regard to case, and usually spells this one `Path`.
        let var = |key: &str| {
            env.iter()
                .rev()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| std::ffi::OsString::from(v))
                .or_else(|| std::env::var_os(key))
        };
        let exts = var("PATHEXT")
            .and_then(|e| e.into_string().ok())
            .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
        if let Some(p) = var("PATH").and_then(|path| find_on_path(name, &path, &exts)) {
            return p;
        }
    }
    #[cfg(not(windows))]
    let _ = env;
    PathBuf::from(name)
}

/// The first `<dir>/<name><ext>` that exists, for a bare `name` without an extension.
#[cfg_attr(not(windows), allow(dead_code))]
fn find_on_path(name: &str, path: &std::ffi::OsStr, exts: &str) -> Option<PathBuf> {
    let bare = std::path::Path::new(name);
    if bare.extension().is_some() || bare.components().count() != 1 {
        return None;
    }
    std::env::split_paths(path).find_map(|dir| {
        exts.split(';')
            .filter(|e| !e.is_empty())
            .map(|e| dir.join(format!("{name}{e}")))
            .find(|p| p.is_file())
    })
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
    let mut chars = path.strip_prefix('/')?.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let tail = chars.as_str();
    if !tail.is_empty() && !tail.starts_with('/') {
        return None;
    }
    Some(format!(
        "{}:/{}",
        drive.to_ascii_uppercase(),
        tail.trim_start_matches('/')
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_script_by_its_bare_name() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        std::fs::write(second.path().join("tool.cmd"), "").unwrap();
        std::fs::write(second.path().join("other.exe"), "").unwrap();
        std::fs::write(first.path().join("other.cmd"), "").unwrap();
        let path = std::env::join_paths([first.path(), second.path()]).unwrap();
        let exts = ".EXE;.cmd";
        assert_eq!(
            find_on_path("tool", &path, exts),
            Some(second.path().join("tool.cmd"))
        );
        // The first folder wins over a better extension in a later one.
        assert_eq!(
            find_on_path("other", &path, exts),
            Some(first.path().join("other.cmd"))
        );
        for name in ["tool.cmd", "missing", "sub/tool"] {
            assert_eq!(find_on_path(name, &path, exts), None, "{name}");
        }
    }

    #[test]
    fn reads_a_bash_drive_path_as_a_drive() {
        assert_eq!(msys_drive("/c/Users/x").as_deref(), Some("C:/Users/x"));
        assert_eq!(msys_drive("/d").as_deref(), Some("D:/"));
        for other in ["/cx/y", "/usr/bin", "c/x", "/", "C:/x", "/1/x"] {
            assert_eq!(msys_drive(other), None, "{other}");
        }
    }
}
