//! What a window opened from the desktop (Finder, the Dock, a Linux launcher, Explorer) lacks and one started from a
//! terminal has: the PATH the person's shell sets up, which codezal's tools run under (node, cargo, Homebrew's git),
//! and a folder to work in, as such a window starts in `/`, in its own folder, or in System32.

use std::path::Path;

/// Whether this runs from an app bundle, as Finder and the Dock start it.
#[cfg(target_os = "macos")]
pub fn from_bundle() -> bool {
    std::env::current_exe().is_ok_and(|e| e.to_string_lossy().contains(".app/Contents/MacOS/"))
}

/// Whether the PATH has to be asked of the login shell: the window was started by the desktop, not a terminal.
#[cfg(target_os = "macos")]
pub fn wants_shell_path() -> bool {
    from_bundle()
}

/// Whether the PATH has to be asked of the login shell. A launcher starts programs with the session's PATH, which
/// lacks what the shell's startup files add (nvm, cargo, ~/.local/bin); a terminal sets TERM, a launcher does not.
/// An AppImage started from a terminal keeps the terminal's.
#[cfg(target_os = "linux")]
pub fn wants_shell_path() -> bool {
    std::env::var_os("TERM").is_none_or(|t| t.is_empty())
}

/// Windows gives every program the PATH kept in the registry, whoever starts it; there is no login shell to ask.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn wants_shell_path() -> bool {
    false
}

/// The PATH the person's login shell sets up, asked of it the way a terminal would start it. `None` when the shell
/// does not answer within a few seconds, so a slow or waiting startup file costs the PATH, not the window.
#[cfg(unix)]
pub fn shell_path() -> Option<String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const MARK: &str = "__codezal_path__";
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_shell().to_owned());
    let mut child = Command::new(shell)
        .args(["-ilc", &format!("printf '\\n{MARK}%s' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let path = text.rsplit_once(MARK)?.1.trim();
    (!path.is_empty()).then(|| path.to_owned())
}

/// No login shell to ask on Windows ([`wants_shell_path`] is false there).
#[cfg(not(unix))]
pub fn shell_path() -> Option<String> {
    None
}

/// The shell to run when nothing names one (a window started with a cleared environment): macOS's own, and on
/// other systems bash where it is installed, else the POSIX shell every one has.
#[cfg(unix)]
pub fn default_shell() -> &'static str {
    if cfg!(target_os = "macos") {
        "/bin/zsh"
    } else if Path::new("/bin/bash").is_file() {
        "/bin/bash"
    } else {
        "/bin/sh"
    }
}

/// Whether `start` is a folder the desktop starts a window in rather than one the person chose: the root a bundle
/// starts in, the folder of the program itself (a launcher or Explorer starts it there), or Windows' System32.
fn launched_in(start: &str, exe_dir: Option<&str>) -> bool {
    if start == "/" || exe_dir.is_some_and(|d| Path::new(d) == Path::new(start)) {
        return true;
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let system = Path::new(&root).join("System32");
        if system
            .to_string_lossy()
            .eq_ignore_ascii_case(start.trim_end_matches('\\'))
        {
            return true;
        }
    }
    false
}

/// The folder a window started in `start` works in: `start` itself, unless the desktop chose it (see
/// [`launched_in`]); then the first project the sidebar keeps that is still there, else the home folder.
pub fn folder(start: &str, kept: &[String], home: Option<&str>, exe_dir: Option<&str>) -> String {
    if !launched_in(start, exe_dir) {
        return start.to_owned();
    }
    kept.iter()
        .find(|f| Path::new(f).is_dir())
        .map(String::to_owned)
        .or_else(|| home.map(str::to_owned))
        .unwrap_or_else(|| start.to_owned())
}

#[cfg(test)]
mod tests {
    use super::folder;

    #[test]
    fn a_window_started_at_the_root_opens_the_first_kept_project_that_is_still_there() {
        let tmp = std::env::temp_dir().display().to_string();
        let kept = vec!["/no/such/folder".to_owned(), tmp.clone()];
        assert_eq!(folder("/", &kept, Some("/Users/x"), None), tmp);
        assert_eq!(folder("/", &[], Some("/Users/x"), None), "/Users/x");
        assert_eq!(folder("/work", &kept, Some("/Users/x"), None), "/work");
    }

    #[test]
    fn a_window_started_in_its_own_folder_opens_a_kept_project_too() {
        let tmp = std::env::temp_dir().display().to_string();
        let kept = vec![tmp.clone()];
        let app = std::env::temp_dir().join("Codezal").display().to_string();
        assert_eq!(folder(&app, &kept, Some("/h"), Some(&app)), tmp);
        assert_eq!(folder(&app, &[], Some("/h"), Some(&app)), "/h");
        assert_eq!(folder("/work", &kept, Some("/h"), Some(&app)), "/work");
    }
}
