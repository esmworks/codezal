//! Telling of a newer release, and `codezal update`.
//!
//! The terminal UI asks npm, where releases are published, for the latest version each time it starts and again every
//! hour while it stays open, in the background so that starting is never held up. The answer is not kept from one start
//! to the next: a release made an hour after the last look is then found at the next start, not a day later, and the
//! request is one small JSON document. A newer one is installed then and there, the way this codezal was installed, so
//! that keeping up needs no command to remember; the program running goes on as it is and the next start runs the new
//! one. Each version is tried once on its own, so a package manager that keeps failing (no rights to the global folder,
//! no network) is not run at every start; `/update` and `codezal update` try again. `"autoUpdate": false` keeps it to
//! saying a newer one is out. Windows does not let a running program be written over, so there it only says.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;

/// The package releases are published as.
pub const PACKAGE: &str = "@esmworks/codezal";
/// Where npm tells the latest version of [`PACKAGE`].
const LATEST: &str = "https://registry.npmjs.org/@esmworks%2Fcodezal/latest";
/// Asks another address in place of [`LATEST`], answering like it. It also turns the check on in a debug build,
/// where it is otherwise off: those are built from source and run by tests, which must not reach the network.
pub const URL_VAR: &str = "CODEZAL_UPDATE_URL";
/// The version installed on its own last, so a failing install is not run again at every start.
const TRIED: &str = "update-tried";
/// Where the package manager's output goes; it outlives the program that started it when that one is quit.
const LOG: &str = "logs/update.log";
/// How long the package manager is given before the install is told as failed.
const INSTALL_TIME: Duration = Duration::from_secs(10 * 60);
const ASK_TIME: Duration = Duration::from_secs(5);
/// Held while the package manager runs, so the hourly look and `/update` never run two installs of the package at
/// once, which would write the same global folder together.
static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// What 0.5.0 to 0.5.2 kept npm's answer in for 20 hours; nothing reads it any more.
const OLD_CHECK: &str = "update-check.json";
/// The version of this codezal.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The address to ask, or `None` where codezal does not look: a debug build with no address given.
fn address() -> Option<String> {
    match std::env::var(URL_VAR).ok().filter(|u| !u.is_empty()) {
        Some(url) => Some(url),
        None if cfg!(debug_assertions) => None,
        None => Some(LATEST.to_string()),
    }
}

/// Asks npm for the latest version.
pub async fn latest(url: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Answer {
        version: String,
    }
    let resp = reqwest::Client::new()
        .get(url)
        .header("accept", "application/json")
        .timeout(ASK_TIME)
        .send()
        .await
        .with_context(|| format!("reaching {url}"))?;
    if !resp.status().is_success() {
        bail!("{url} answered HTTP {}", resp.status());
    }
    let answer: Answer = resp
        .json()
        .await
        .with_context(|| format!("{url} did not name a version"))?;
    if parse(&answer.version).is_none() {
        bail!("{url} named `{}`, which is not a version", answer.version);
    }
    Ok(answer.version)
}

/// A newer version than this one, for the terminal UI to tell of. npm is asked each time, which fails quietly: no
/// network is no reason to say anything.
pub async fn newer() -> Option<String> {
    let url = address()?;
    let latest = match latest(&url).await {
        Ok(v) => v,
        Err(e) => {
            tracing::debug!("update check: {e:#}");
            return None;
        }
    };
    is_newer(&latest, VERSION).then_some(latest)
}

/// `major.minor.patch` and whether it is a pre-release.
fn parse(v: &str) -> Option<((u64, u64, u64), bool)> {
    let v = v.trim().trim_start_matches('v');
    let v = v.split('+').next()?;
    let (core, pre) = match v.split_once('-') {
        Some((c, _)) => (c, true),
        None => (v, false),
    };
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let n = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some((n, pre))
}

/// Whether `latest` is newer than `current`; a release is newer than its own pre-releases.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse(latest), parse(current)) {
        (Some((l, l_pre)), Some((c, c_pre))) => l > c || (l == c && c_pre && !l_pre),
        _ => false,
    }
}

/// How this codezal was installed, which says how to update it.
#[derive(Debug, Clone, PartialEq)]
pub enum Installed {
    /// From npm, or another package manager installing npm packages, globally.
    Package { manager: &'static str },
    /// Some other way, such as `cargo install` or a build from source.
    Other(PathBuf),
}

impl Installed {
    /// Tells from where the running binary is. npm puts it in the platform package, inside `node_modules`.
    pub fn of(exe: &Path) -> Installed {
        let text = exe.to_string_lossy().replace('\\', "/");
        if !text.contains("/node_modules/@esmworks/codezal-") {
            return Installed::Other(exe.to_path_buf());
        }
        let manager = if text.contains("/.bun/") {
            "bun"
        } else if text.contains("/pnpm/") || text.contains("/.pnpm/") {
            "pnpm"
        } else {
            "npm"
        };
        Installed::Package { manager }
    }

    /// The command that installs the latest release, for a package.
    pub fn command(&self) -> Option<Vec<String>> {
        let Installed::Package { manager } = self else {
            return None;
        };
        let install = match *manager {
            "bun" | "pnpm" => "add",
            _ => "install",
        };
        Some(
            [*manager, install, "-g", &format!("{PACKAGE}@latest")]
                .map(str::to_string)
                .to_vec(),
        )
    }
}

/// What looking for a newer release came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// This is the latest.
    Latest,
    /// A newer one is out and was not installed; `how` says how to get it.
    Out { version: String, how: String },
    /// A newer one was installed; the next start runs it.
    Installed(String),
    /// Installing a newer one failed, for `why`.
    Failed { version: String, why: String },
}

/// The terminal UI's look, at the start and every hour after: a newer release than this one, installed unless
/// `install` is off or this version was tried on its own before. `None` when there is none, or no answer to tell of.
pub async fn look(home: &Path, install: bool) -> Option<Found> {
    let _ = std::fs::remove_file(home.join(OLD_CHECK));
    let version = newer().await?;
    let exe = this_exe().unwrap_or_default();
    Some(on_start(home, &exe, version, install).await)
}

/// Where this codezal's program is, its links followed: where a package manager puts a new one.
fn this_exe() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// What a look does about `version`, a newer release than this one; `exe` is this codezal's program.
async fn on_start(home: &Path, exe: &Path, version: String, install: bool) -> Found {
    if !install {
        return Found::Out {
            version,
            how: "quit and run `codezal update`".into(),
        };
    }
    let tried = std::fs::read_to_string(home.join(TRIED)).unwrap_or_default();
    if tried.trim() == version {
        // Another codezal open meanwhile may have installed it since this one started.
        if version_of(exe).await.ends_with(&version) {
            return Found::Installed(version);
        }
        return Found::Out {
            version,
            how: "installing it on its own was tried and did not put it in place; /update tries again".into(),
        };
    }
    install_running(home, version).await
}

/// Asks for the latest version anew and installs it when it is newer: `/update` in the terminal UI.
pub async fn update_now(home: &Path) -> Result<Found> {
    let latest = check_now().await?;
    if !is_newer(&latest, VERSION) {
        return Ok(Found::Latest);
    }
    Ok(install_running(home, latest).await)
}

/// Installs `version` over the running codezal the way it was installed, with the package manager's output in
/// the log rather than on the screen the terminal UI draws.
async fn install_running(home: &Path, version: String) -> Found {
    let exe = match this_exe() {
        Ok(exe) => exe,
        Err(e) => {
            return Found::Failed {
                version,
                why: format!("cannot tell where this codezal is: {e}"),
            }
        }
    };
    let Some(command) = Installed::of(&exe).command() else {
        return Found::Out {
            version,
            how: "this codezal was built from source, so update it from there".into(),
        };
    };
    if cfg!(windows) {
        return Found::Out {
            version,
            how: format!("close every codezal, then run `{}`", command.join(" ")),
        };
    }
    let _one_at_a_time = INSTALLING.lock().await;
    // An install that held the lock before this one may have put this very version in place.
    if version_of(&exe).await.ends_with(&version) {
        return Found::Installed(version);
    }
    if let Err(e) = std::fs::write(home.join(TRIED), &version) {
        tracing::debug!("cannot keep the version tried: {e}");
    }
    install(&command, &exe, version, &home.join(LOG)).await
}

/// Runs `command`, its output to `log`, and tells whether `exe` is `version` after it.
async fn install(command: &[String], exe: &Path, version: String, log: &Path) -> Found {
    let shown = command.join(" ");
    let failed = |why: String| Found::Failed {
        version: version.clone(),
        why,
    };
    let Some((program, args)) = command.split_first() else {
        return failed("there is no command to run".into());
    };
    let output = match open_log(log) {
        Ok(o) => o,
        Err(e) => return failed(format!("cannot write {}: {e}", log.display())),
    };
    let mut child = tokio::process::Command::new(program);
    child
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(output.0)
        .stderr(output.1);
    // A group of its own, so closing the terminal while it runs does not stop it halfway through writing the
    // global package, which would leave no codezal that starts.
    #[cfg(unix)]
    child.process_group(0);
    let child = child.status();
    match tokio::time::timeout(INSTALL_TIME, child).await {
        Err(_) => return failed(format!("`{shown}` did not finish in 10 minutes")),
        Ok(Err(e)) => return failed(format!("cannot run {}: {e}", program)),
        Ok(Ok(s)) if !s.success() => {
            let tail = std::fs::read_to_string(log).unwrap_or_default();
            let last = tail
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            return failed(format!(
                "`{shown}` ended with {s}: {}; all it said is in {}",
                last.trim(),
                log.display()
            ));
        }
        Ok(Ok(_)) => {}
    }
    let now = version_of(exe).await;
    if now.ends_with(&version) {
        return Found::Installed(version);
    }
    failed(format!(
        "`{shown}` finished, but {} says `{now}`; the package may be installed elsewhere than this codezal",
        exe.display()
    ))
}

/// The log for one install, written anew, as the two handles a child's output and errors take.
fn open_log(log: &Path) -> std::io::Result<(std::fs::File, std::fs::File)> {
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::File::create(log)?;
    Ok((file.try_clone()?, file))
}

/// What `exe --version` says, or nothing.
pub async fn version_of(exe: &Path) -> String {
    tokio::process::Command::new(exe)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Asks for the latest version, in a debug build too: `/update` and `codezal update`.
pub async fn check_now() -> Result<String> {
    let url = std::env::var(URL_VAR)
        .ok()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| LATEST.to_string());
    latest(&url).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number_and_a_release_beats_its_pre_release() {
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(is_newer("v0.4.1", "0.4.0"));
        assert!(!is_newer("0.4.0", "0.4.0"));
        assert!(!is_newer("0.3.9", "0.4.0"));
        assert!(is_newer("0.5.0", "0.5.0-beta.1"));
        assert!(!is_newer("0.5.0-beta.2", "0.5.0"));
        assert!(!is_newer("latest", "0.4.0"));
        assert!(!is_newer("0.5", "0.4.0"));
    }

    #[test]
    fn the_way_it_was_installed_is_told_by_where_it_is() {
        let npm = Installed::of(Path::new(
            "/usr/local/lib/node_modules/@esmworks/codezal/node_modules/@esmworks/codezal-darwin-arm64/bin/codezal",
        ));
        assert_eq!(npm, Installed::Package { manager: "npm" });
        assert_eq!(
            npm.command().unwrap().join(" "),
            "npm install -g @esmworks/codezal@latest"
        );
        let bun = Installed::of(Path::new(
            "/home/u/.bun/install/global/node_modules/@esmworks/codezal-linux-x64/bin/codezal",
        ));
        assert_eq!(
            bun.command().unwrap().join(" "),
            "bun add -g @esmworks/codezal@latest"
        );
        let windows = Installed::of(Path::new(
            r"C:\Users\u\AppData\Roaming\npm\node_modules\@esmworks\codezal-win32-x64\bin\codezal.exe",
        ));
        assert_eq!(windows, Installed::Package { manager: "npm" });
        let cargo = Installed::of(Path::new("/home/u/.cargo/bin/codezal"));
        assert!(matches!(cargo, Installed::Other(_)));
        assert_eq!(cargo.command(), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_install_is_told_by_the_version_the_program_says_after_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("codezal");
        std::fs::write(&exe, "#!/bin/sh\necho codezal 9.9.9\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = dir.path().join("logs/update.log");
        let sh = |script: &str| ["sh", "-c", script].map(str::to_string).to_vec();

        let ok = install(&sh("echo added"), &exe, "9.9.9".into(), &log).await;
        assert_eq!(ok, Found::Installed("9.9.9".into()));
        assert_eq!(std::fs::read_to_string(&log).unwrap().trim(), "added");

        // The package manager's last words say why it failed.
        let refused = install(
            &sh("echo trying; echo 'EACCES: permission denied' >&2; exit 243"),
            &exe,
            "9.9.9".into(),
            &log,
        )
        .await;
        let Found::Failed { why, .. } = refused else {
            panic!("{refused:?}")
        };
        assert!(why.contains("243: EACCES: permission denied;"), "{why}");

        // A package put somewhere this codezal is not leaves it as it was.
        let elsewhere = install(&sh("true"), &exe, "10.0.0".into(), &log).await;
        assert!(
            matches!(&elsewhere, Found::Failed { why, .. } if why.contains("says `codezal 9.9.9`")),
            "{elsewhere:?}"
        );
    }

    #[tokio::test]
    async fn a_version_tried_on_its_own_is_not_installed_again_at_the_next_start() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(TRIED), "99.0.0").unwrap();
        let exe = home.path().join("no-codezal-here");
        let found = on_start(home.path(), &exe, "99.0.0".into(), true).await;
        assert_eq!(
            found,
            Found::Out {
                version: "99.0.0".into(),
                how: "installing it on its own was tried and did not put it in place; /update tries again".into()
            }
        );
        let told = on_start(home.path(), &exe, "99.0.0".into(), false).await;
        assert!(matches!(told, Found::Out { how, .. } if how.contains("codezal update")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_version_another_codezal_installed_meanwhile_is_told_as_installed() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(TRIED), "99.0.0").unwrap();
        let exe = home.path().join("codezal");
        std::fs::write(&exe, "#!/bin/sh\necho codezal 99.0.0\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let found = on_start(home.path(), &exe, "99.0.0".into(), true).await;
        assert_eq!(found, Found::Installed("99.0.0".into()));
    }

    #[tokio::test]
    async fn a_look_removes_the_answer_older_releases_kept() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(OLD_CHECK),
            r#"{"checkedAt":1,"latest":"0.5.1"}"#,
        )
        .unwrap();
        // A debug build with no address given does not ask npm, so this looks no further.
        if std::env::var(URL_VAR).is_ok() {
            return;
        }
        assert_eq!(look(home.path(), true).await, None);
        assert!(!home.path().join(OLD_CHECK).exists());
    }
}
