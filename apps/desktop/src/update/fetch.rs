//! The work behind an update, done with the system's own tools (`curl`, and on macOS `hdiutil`, `ditto`,
//! `codesign`) so the window carries no HTTP client: reading the release list everywhere, and on macOS
//! downloading and opening the disk image, checking the app in it, and swapping it for the running one. Windows 10
//! and later ship curl too.

#[cfg(target_os = "macos")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;
use std::process::Stdio;

#[cfg(target_os = "macos")]
use super::Release;

/// The body at `url`, failing on an HTTP error.
pub fn get(url: &str) -> Result<String, String> {
    let out = crate::proc::command("curl")
        .args([
            "-fsSL",
            "--max-time",
            "30",
            "-H",
            "Accept: application/vnd.github+json",
            url,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(said(&out.stderr));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
/// The running app's bundle: the `.app` folder its program is in.
pub fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|a| a.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

#[cfg(target_os = "macos")]
/// Downloads the release's disk image, copies the app in it beside the running one under a hidden name, and
/// checks that it is signed, unchanged, by the team that signed the running one. Gives the copy's path.
pub fn download(r: &Release) -> Result<PathBuf, String> {
    let running = bundle().ok_or_else(|| super::words::no_bundle().to_owned())?;
    let dir = running
        .parent()
        .ok_or_else(|| super::words::no_bundle().to_owned())?;
    let staged = dir.join(format!(".Codezal-{}.app", r.version));
    // One downloaded at an earlier start, and not restarted into, is taken as it is if it still checks out.
    if staged.is_dir() && same_signer(&running, &staged).is_ok() {
        return Ok(staged);
    }
    let work = std::env::temp_dir().join(format!("codezal-update-{}", r.version));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let dmg = work.join("Codezal.dmg");
    run(Command::new("curl")
        .args(["-fsSL", "--retry", "2", "-o"])
        .arg(&dmg)
        .arg(&r.asset))?;
    let mount = work.join("mount");
    std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    run(Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(&dmg))?;
    let copied = copy_app(&mount, &staged);
    let _ = run(Command::new("hdiutil")
        .arg("detach")
        .arg(&mount)
        .arg("-quiet"));
    let _ = std::fs::remove_dir_all(&work);
    copied?;
    if let Err(e) = same_signer(&running, &staged) {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(e);
    }
    Ok(staged)
}

#[cfg(target_os = "macos")]
fn copy_app(mount: &Path, to: &Path) -> Result<(), String> {
    let app = std::fs::read_dir(mount)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or_else(|| super::words::no_app_in_image().to_owned())?;
    let _ = std::fs::remove_dir_all(to);
    run(Command::new("ditto").arg(&app).arg(to))
}

#[cfg(target_os = "macos")]
/// Removes the apps downloaded beside the running one for versions other than `keep`: older ones left by an
/// update that was never restarted into, and the one an update moved aside.
pub fn tidy(keep: Option<&str>) {
    let Some(dir) = bundle().and_then(|b| b.parent().map(Path::to_path_buf)) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(version) = name
            .strip_prefix(".Codezal-")
            .and_then(|n| n.strip_suffix(".app"))
        else {
            continue;
        };
        if Some(version) != keep {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(target_os = "macos")]
/// The new app's signature holds and names the running app's team; an unsigned running app takes nothing.
fn same_signer(running: &Path, new: &Path) -> Result<(), String> {
    run(Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(new))?;
    match (team(running), team(new)) {
        (Some(a), Some(b)) if a == b => Ok(()),
        _ => Err(super::words::other_signer().to_owned()),
    }
}

#[cfg(target_os = "macos")]
fn team(app: &Path) -> Option<String> {
    let out = Command::new("codesign")
        .args(["-dv", "--verbose=2"])
        .arg(app)
        .output()
        .ok()?;
    // codesign tells what it found on its error stream.
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "not set")
        .map(str::to_owned)
}

#[cfg(target_os = "macos")]
/// Swaps the downloaded app in for the running one, which keeps running from where it was moved, and leaves a
/// shell to open the new one once this process has gone and to remove the old one.
pub fn install(staged: &Path) -> Result<(), String> {
    let running = bundle().ok_or_else(|| super::words::no_bundle().to_owned())?;
    let dir = running
        .parent()
        .ok_or_else(|| super::words::no_bundle().to_owned())?;
    let old = dir.join(".Codezal-old.app");
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(&running, &old).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(staged, &running) {
        let _ = std::fs::rename(&old, &running);
        return Err(e.to_string());
    }
    // The paths go in as arguments, never into the script's text.
    Command::new("/bin/sh")
        .args([
            "-c",
            "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; rm -rf \"$2\"; open \"$3\"",
            "sh",
        ])
        .arg(std::process::id().to_string())
        .arg(&old)
        .arg(&running)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(said(&out.stderr))
    }
}

/// The last line a tool wrote on its error stream, which says what went wrong.
fn said(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("failed")
        .trim()
        .to_owned()
}
