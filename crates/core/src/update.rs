//! Telling of a newer release, and `codezal update`.
//!
//! The terminal UI asks npm, where releases are published, for the latest version at most once a day, in the
//! background so that starting is never held up, and keeps the answer in `update-check.json` in codezal's home.
//! Nothing is installed on its own: a program that changes itself surprises the person using it, may need rights
//! they would rather grant themselves, and would spread a bad release to everyone before anyone could stop it. It
//! says that a newer one is out, and `codezal update` installs it when asked.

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

    #[test]
    fn a_kept_answer_is_read_back() {
        let home = tempfile::tempdir().unwrap();
        keep(home.path(), "9.9.9");
        let c = read(home.path()).unwrap();
        assert_eq!(c.latest, "9.9.9");
        assert!(now() - c.checked_at < 60);
    }
}
