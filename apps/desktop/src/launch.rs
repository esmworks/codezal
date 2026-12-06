//! What a window opened from Finder or the Dock lacks and one started from a terminal has: the PATH the person's
//! shell sets up, which codezal's tools run under (node, cargo, Homebrew's git), and a folder to work in, as such a
//! window starts in `/`.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Whether this runs from an app bundle, as Finder and the Dock start it.
pub fn from_bundle() -> bool {
    std::env::current_exe().is_ok_and(|e| e.to_string_lossy().contains(".app/Contents/MacOS/"))
}

/// The PATH the person's login shell sets up, asked of it the way a terminal would start it. `None` when the shell
/// does not answer within a few seconds, so a slow or waiting startup file costs the PATH, not the window.
pub fn shell_path() -> Option<String> {
    const MARK: &str = "__codezal_path__";
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/zsh".into());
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

/// The folder a window started in `start` works in: `start` itself, unless it is the root a bundle starts in; then
/// the first project the sidebar keeps that is still there, else the home folder.
pub fn folder(start: &str, kept: &[String], home: Option<&str>) -> String {
    if start != "/" {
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
        assert_eq!(folder("/", &kept, Some("/Users/x")), tmp);
        assert_eq!(folder("/", &[], Some("/Users/x")), "/Users/x");
        assert_eq!(folder("/work", &kept, Some("/Users/x")), "/work");
    }
}
