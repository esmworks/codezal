//! Telling of a newer release, and `codezal update`.
//!
//! The terminal UI asks npm, where releases are published, for the latest version at most once a day, in the
//! background so that starting is never held up, and keeps the answer in `update-check.json` in codezal's home.
//! A newer one is installed then and there, the way this codezal was installed, so that keeping up needs no
//! command to remember; the program running goes on as it is and the next start runs the new one. Each version is
//! tried once on its own, so a package manager that keeps failing (no rights to the global folder, no network) is
//! not run at every start; `/update` and `codezal update` try again. `"autoUpdate": false` keeps it to saying a
//! newer one is out. Windows does not let a running program be written over, so there it only says.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

/// The package releases are published as.
pub const PACKAGE: &str = "@esmworks/codezal";
/// Where npm tells the latest version of [`PACKAGE`].
const LATEST: &str = "https://registry.npmjs.org/@esmworks%2Fcodezal/latest";
/// Asks another address in place of [`LATEST`], answering like it. It also turns the check on in a debug build,
/// where it is otherwise off: those are built from source and run by tests, which must not reach the network.
pub const URL_VAR: &str = "CODEZAL_UPDATE_URL";
pub const FILE: &str = "update-check.json";
/// The version installed on its own last, so a failing install is not run again at every start.
const TRIED: &str = "update-tried";
/// Where the package manager's output goes; it outlives the program that started it when that one is quit.
const LOG: &str = "logs/update.log";
/// How long the package manager is given before the install is told as failed.
const INSTALL_TIME: Duration = Duration::from_secs(10 * 60);
/// How long an answer is kept before npm is asked again.
const KEEP: Duration = Duration::from_secs(20 * 60 * 60);
const ASK_TIME: Duration = Duration::from_secs(5);
/// The version of this codezal.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checked {
    /// Seconds since 1970.
    checked_at: u64,
    latest: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The address to ask, or `None` where codezal does not look: a debug build with no address given.
fn address() -> Option<String> {
    match std::env::var(URL_VAR).ok().filter(|u| !u.is_empty()) {
        Some(url) => Some(url),
        None if cfg!(debug_assertions) => None,
        None => Some(LATEST.to_string()),
    }
}

fn read(home: &Path) -> Option<Checked> {
    serde_json::from_str(&std::fs::read_to_string(home.join(FILE)).ok()?).ok()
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

fn keep(home: &Path, latest: &str) {
    let text = serde_json::to_string(&Checked {
        checked_at: now(),
        latest: latest.to_string(),
    })
    .unwrap_or_default();
    let _ = std::fs::create_dir_all(home);
    if let Err(e) = std::fs::write(home.join(FILE), text) {
        tracing::debug!("cannot keep the update check: {e}");
    }
}

/// A newer version than this one, to tell of when the terminal UI starts. The kept answer is used while it is
/// fresh; otherwise npm is asked, which fails quietly: no network is no reason to say anything.
pub async fn newer(home: &Path) -> Option<String> {
    let url = address()?;
    let kept = read(home).filter(|c| now().saturating_sub(c.checked_at) < KEEP.as_secs());
    let latest = match kept {
        Some(c) => c.latest,
        None => match latest(&url).await {
            Ok(v) => {
                keep(home, &v);
                v
            }
            Err(e) => {
                tracing::debug!("update check: {e:#}");
                return None;
            }
        },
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

/// The terminal UI's look when it starts: a newer release than this one, installed unless `install` is off or
/// this version was tried on its own before. `None` when there is none, or no answer to tell of.
pub async fn daily(home: &Path, install: bool) -> Option<Found> {
    let version = newer(home).await?;
    Some(on_start(home, version, install).await)
}

/// What starting does about `version`, a newer release than this one.
async fn on_start(home: &Path, version: String, install: bool) -> Found {
    if !install {
        return Found::Out {
            version,
            how: "quit and run `codezal update`".into(),
        };
    }
    let tried = std::fs::read_to_string(home.join(TRIED)).unwrap_or_default();
    if tried.trim() == version {
        return Found::Out {
            version,
            how: "it was installed on its own already, or tried; /update tries again".into(),
        };
    }
    install_running(home, version).await
}

/// Asks for the latest version anew and installs it when it is newer: `/update` in the terminal UI.
pub async fn update_now(home: &Path) -> Result<Found> {
    let latest = check_now(home).await?;
    if !is_newer(&latest, VERSION) {
        return Ok(Found::Latest);
    }
    Ok(install_running(home, latest).await)
}

/// Installs `version` over the running codezal the way it was installed, with the package manager's output in
/// the log rather than on the screen the terminal UI draws.
async fn install_running(home: &Path, version: String) -> Found {
    let exe = match std::env::current_exe() {
        Ok(exe) => std::fs::canonicalize(&exe).unwrap_or(exe),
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
    let output = match open_log(log) {
        Ok(o) => o,
        Err(e) => return failed(format!("cannot write {}: {e}", log.display())),
    };
    let mut child = tokio::process::Command::new(&command[0]);
    child
        .args(&command[1..])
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
        Ok(Err(e)) => return failed(format!("cannot run {}: {e}", command[0])),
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

/// Asks for the latest version anew, and keeps the answer for the terminal UI.
pub async fn check_now(home: &Path) -> Result<String> {
    let url = std::env::var(URL_VAR)
        .ok()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| LATEST.to_string());
    let v = latest(&url).await?;
    keep(home, &v);
    Ok(v)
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
        let found = on_start(home.path(), "99.0.0".into(), true).await;
        assert_eq!(
            found,
            Found::Out {
                version: "99.0.0".into(),
                how: "it was installed on its own already, or tried; /update tries again".into()
            }
        );
        let told = on_start(home.path(), "99.0.0".into(), false).await;
        assert!(matches!(told, Found::Out { how, .. } if how.contains("codezal update")));
    }

    #[test]
    fn a_kept_answer_is_read_back() {
        let home = tempfile::tempdir().unwrap();
        keep(home.path(), "9.9.9");
        let c = read(home.path()).unwrap();
        assert_eq!(c.latest, "9.9.9");
        assert!(now() - c.checked_at < 60);
    }
}
