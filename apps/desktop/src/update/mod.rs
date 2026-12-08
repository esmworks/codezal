//! The window's own updates. A newer release on GitHub with a package for this system is told on a card at the
//! foot of the sidebar. The command line and the window share one version from 2.2.0 on, released as `v<version>`;
//! earlier windows were released apart as `desktop-v<version>`, and 2.2.0 is released under both tags, since a 2.1.0
//! window looks only at those. A `v*` release from before the shared version holds no window package and is passed
//! over.
//!
//! On macOS, on a press or by itself when the person asked for that, its disk image is downloaded, the app in it is
//! copied beside the running one and checked to be signed by the same team, and "Restart" puts it in the running
//! one's place and opens it. Windows and Linux packages are not signed yet, so nothing there could show a download
//! came from the same hands: the card's button opens the package in the browser, to be unpacked over this one by
//! hand, and the settings say so.
//!
//! Only a packaged window updates: an app bundle on macOS, a folder with the agent beside the window (the Windows
//! zip, the Linux tar.gz) or an AppImage. A build run from the source tree has nothing to replace, and says so.

mod fetch;
pub mod words;

use std::path::PathBuf;

use rune::{El, Tx, col, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use crate::host::Host;
use crate::panel::work::{Pending, arrived};
use crate::settings::view::{button, style};

/// The releases asked for, newest first. `CODEZAL_DESKTOP_RELEASES` puts another address in its place (a
/// `file://` one for a test), and turns updates on in a window run outside a bundle.
const RELEASES: &str = "https://api.github.com/repos/esmworks/codezal/releases?per_page=30";
const RELEASES_VAR: &str = "CODEZAL_DESKTOP_RELEASES";
/// How a release offering the window is tagged: the shared `v*` from 2.2.0 on, and `desktop-v*` before it.
const TAGS: [&str; 2] = ["v", "desktop-v"];
/// The first look waits until the window has settled; later ones come every hour, well inside GitHub's limit
/// for an address that does not sign in.
const FIRST_AFTER_MS: i64 = 20_000;
const EVERY_MS: i64 = 60 * 60 * 1000;
/// A look that failed is tried again sooner.
const RETRY_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// The package for this system and processor: a disk image, a zip, an AppImage or a tar.gz.
    pub asset: String,
    /// The release's page, with its notes.
    pub page: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Quiet,
    Available(Release),
    /// macOS only: elsewhere the browser downloads.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Downloading(Release),
    /// Downloaded and checked; the app waits beside the running one.
    Ready(Release, PathBuf),
    /// Sent to the browser to download, to be put in place by hand (Windows, Linux; never on macOS).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Opened(Release),
    Failed(Release, String),
}

#[derive(Default)]
pub struct State {
    pub phase: Phase,
    /// When the next look is due; 0 until the first tick sets it.
    next_ms: i64,
    looking: Option<Pending<Result<Option<Release>, String>>>,
    fetching: Option<Pending<Result<PathBuf, String>>>,
    /// The version whose card was put away with "Later": the card stays away for it, not for a newer one.
    put_aside: Option<String>,
    /// How the last look went, for the settings: `Ok` when it found nothing newer.
    pub looked: Option<Result<(), String>>,
}

impl State {
    pub fn looking(&self) -> bool {
        self.looking.is_some()
    }
}

/// Whether this window can update: run from its package, or pointed at other releases for a test.
pub fn enabled() -> bool {
    packaged() || std::env::var_os(RELEASES_VAR).is_some()
}

/// Whether a downloaded update is put in place by the window itself, which needs a signature to check it by.
pub fn installs_in_place() -> bool {
    cfg!(target_os = "macos")
}

#[cfg(target_os = "macos")]
fn packaged() -> bool {
    crate::launch::from_bundle()
}

/// Run as an AppImage, or from a folder that carries the agent beside the window, as the packages do.
#[cfg(not(target_os = "macos"))]
fn packaged() -> bool {
    std::env::var_os("APPIMAGE").is_some()
        || std::env::current_exe().is_ok_and(|e| {
            e.with_file_name(if cfg!(windows) {
                "codezal.exe"
            } else {
                "codezal"
            })
            .is_file()
        })
}

fn releases_url() -> String {
    std::env::var(RELEASES_VAR).unwrap_or_else(|_| RELEASES.to_owned())
}

/// How this system's package ends, as the packaging scripts name it. A shipped Mac matches on `-arm64.dmg` and
/// `-x64.dmg`, so no other package may end so.
#[cfg(target_os = "macos")]
fn suffix() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "-arm64.dmg"
    } else {
        "-x64.dmg"
    }
}

#[cfg(target_os = "windows")]
fn suffix() -> &'static str {
    "-windows-x64.zip"
}

/// An AppImage is offered the next AppImage, an unpacked tar.gz the next tar.gz.
#[cfg(target_os = "linux")]
fn suffix() -> &'static str {
    if std::env::var_os("APPIMAGE").is_some() {
        "-linux-x86_64.AppImage"
    } else {
        "-linux-x64.tar.gz"
    }
}

/// No package is built for this system, so no release offers one.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn suffix() -> &'static str {
    "-none"
}

/// Takes the answers in and starts the looks and downloads that are due.
pub fn tick(s: &mut Host) -> bool {
    if !enabled() {
        return false;
    }
    let mut changed = false;
    if let Some(found) = arrived(&mut s.update.looking) {
        changed = true;
        found_(s, found);
    }
    if let Some(done) = arrived(&mut s.update.fetching) {
        changed = true;
        let u = &mut s.update;
        if let Phase::Downloading(r) = std::mem::take(&mut u.phase) {
            u.phase = match done {
                Ok(app) => Phase::Ready(r, app),
                Err(e) => Phase::Failed(r, e),
            };
        }
    }
    let u = &mut s.update;
    if u.next_ms == 0 {
        u.next_ms = s.now_ms + FIRST_AFTER_MS;
    }
    if s.now_ms >= u.next_ms {
        look(s);
    }
    changed
}

/// Looks for a newer release now, unless a look is under way or one is already downloading or downloaded.
pub fn look(s: &mut Host) {
    let u = &mut s.update;
    u.next_ms = s.now_ms + EVERY_MS;
    if u.looking.is_some() || matches!(u.phase, Phase::Downloading(_) | Phase::Ready(..)) {
        return;
    }
    let url = releases_url();
    u.looking = Some(Pending::spawn(s.waker.as_ref(), move || {
        let body = fetch::get(&url)?;
        let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let found = newest(&v, env!("CARGO_PKG_VERSION"), suffix());
        #[cfg(target_os = "macos")]
        fetch::tidy(found.as_ref().map(|r| r.version.as_str()));
        Ok(found)
    }));
}

fn found_(s: &mut Host, found: Result<Option<Release>, String>) {
    let u = &mut s.update;
    match found {
        Err(e) => {
            u.looked = Some(Err(e));
            u.next_ms = s.now_ms + RETRY_MS;
        }
        Ok(None) => {
            u.looked = Some(Ok(()));
            if matches!(u.phase, Phase::Available(_)) {
                u.phase = Phase::Quiet;
            }
        }
        Ok(Some(r)) => {
            u.looked = Some(Ok(()));
            if matches!(
                u.phase,
                Phase::Downloading(_) | Phase::Ready(..) | Phase::Opened(_)
            ) {
                return;
            }
            u.phase = Phase::Available(r);
            #[cfg(target_os = "macos")]
            if s.settings.prefs.auto_update {
                fetch_now(s);
            }
        }
    }
}

/// Downloads the release on offer, or the one that failed, again.
#[cfg(target_os = "macos")]
pub fn download(s: &mut Host, _tx: &mut Tx) {
    fetch_now(s);
}

#[cfg(target_os = "macos")]
fn fetch_now(s: &mut Host) {
    let u = &mut s.update;
    let r = match &u.phase {
        Phase::Available(r) | Phase::Failed(r, _) => r.clone(),
        _ => return,
    };
    u.phase = Phase::Downloading(r.clone());
    u.fetching = Some(Pending::spawn(s.waker.as_ref(), move || {
        fetch::download(&r)
    }));
}

/// Opens the package on offer in the browser, which downloads it; it is unpacked over this one by hand, since an
/// unsigned package could not be checked here (see the module's note).
#[cfg(not(target_os = "macos"))]
pub fn download(s: &mut Host, tx: &mut Tx) {
    let r = match &s.update.phase {
        Phase::Available(r) | Phase::Failed(r, _) => r.clone(),
        _ => return,
    };
    s.update.phase = match tx.open_url(&r.asset) {
        Ok(()) => Phase::Opened(r),
        Err(e) => Phase::Failed(r, e.to_string()),
    };
}

/// Puts the downloaded app in the running one's place, opens it once this one has gone, and quits.
#[cfg(target_os = "macos")]
fn restart(s: &mut Host, tx: &mut Tx) {
    let Phase::Ready(r, app) = s.update.phase.clone() else {
        return;
    };
    match fetch::install(&app) {
        Ok(()) => tx.quit(),
        Err(e) => {
            s.update.phase = Phase::Failed(r, e);
            tx.instant();
        }
    }
}

/// The newest release of the desktop app above `current` with a package whose name ends in `suffix`. Drafts and
/// pre-releases are not offered.
pub fn newest(releases: &Value, current: &str, suffix: &str) -> Option<Release> {
    let current = parse(current)?;
    releases
        .as_array()?
        .iter()
        .filter(|r| r["draft"].as_bool() != Some(true) && r["prerelease"].as_bool() != Some(true))
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            let version = TAGS.iter().find_map(|t| tag.strip_prefix(t))?;
            let n = parse(version)?;
            let asset = r["assets"]
                .as_array()?
                .iter()
                .filter_map(|a| a["browser_download_url"].as_str())
                .find(|u| u.ends_with(suffix))?;
            Some((
                n,
                Release {
                    version: version.to_owned(),
                    asset: asset.to_owned(),
                    page: r["html_url"].as_str().unwrap_or_default().to_owned(),
                },
            ))
        })
        .filter(|(n, _)| *n > current)
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, r)| r)
}

/// `major.minor.patch`; anything else is not a version this offers.
fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().split('.').map(|p| p.parse::<u64>().ok());
    let n = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(n)
}

/// The card at the foot of the sidebar, while there is something to tell.
pub fn card(s: &Host, p: &Pal) -> Option<El> {
    let u = &s.update;
    let (title, body, actions): (&str, String, Vec<El>) = match &u.phase {
        Phase::Quiet => return None,
        Phase::Available(r) if u.put_aside.as_deref() == Some(r.version.as_str()) => return None,
        Phase::Available(r) => (
            words::title(),
            words::available(&r.version),
            vec![
                button(p, "update-download", words::download()).on_press_tx(
                    |s: &mut Host, tx: &mut Tx| {
                        download(s, tx);
                        tx.instant();
                    },
                ),
                button(p, "update-later", words::later()).on_press_tx(
                    |s: &mut Host, tx: &mut Tx| {
                        if let Phase::Available(r) = &s.update.phase {
                            s.update.put_aside = Some(r.version.clone());
                        }
                        tx.instant();
                    },
                ),
                notes(p, &r.page),
            ],
        ),
        Phase::Downloading(r) => (
            words::title(),
            format!("{} {}", words::available(&r.version), words::downloading()),
            vec![],
        ),
        Phase::Ready(r, _) => (
            words::title(),
            format!("{} {}", words::available(&r.version), words::ready()),
            ready_actions(p),
        ),
        Phase::Opened(r) => (
            words::title(),
            words::opened(&r.version),
            vec![notes(p, &r.page)],
        ),
        Phase::Failed(_, e) => (
            words::failed(),
            e.clone(),
            vec![button(p, "update-retry", words::retry()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    download(s, tx);
                    tx.instant();
                },
            )],
        ),
    };
    let mut card = col()
        .key("update")
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(6.0)
        .radius(10.0)
        .fill(p.layer2)
        .border(1.0, p.border_muted)
        .role("note")
        .child(
            text(title.to_owned())
                .font(style(13.0, 600.0))
                .color(p.text),
        )
        .child(
            text(body)
                .font(style(12.0, 400.0))
                .color(p.muted)
                .wrap()
                .w_full(),
        );
    if !actions.is_empty() {
        card = card.child(row().gap(6.0).pt(2.0).center_y().children(actions));
    }
    Some(card)
}

/// "Restart", which puts the downloaded app in place; only macOS gets this far.
#[cfg(target_os = "macos")]
fn ready_actions(p: &Pal) -> Vec<El> {
    vec![button(p, "update-restart", words::restart()).on_press_tx(restart)]
}

#[cfg(not(target_os = "macos"))]
fn ready_actions(_p: &Pal) -> Vec<El> {
    Vec::new()
}

fn notes(p: &Pal, page: &str) -> El {
    let page = page.to_owned();
    text(words::notes().to_owned())
        .key("update-notes")
        .font(style(12.0, 400.0))
        .color(p.muted)
        .role("link")
        .on_press_tx(move |_s: &mut Host, tx: &mut Tx| {
            let _ = tx.open_url(&page);
        })
}

/// What the settings say of updates now.
pub fn status(s: &Host) -> String {
    if !enabled() {
        return words::disabled().to_owned();
    }
    let u = &s.update;
    match &u.phase {
        Phase::Available(r) => return words::available(&r.version),
        Phase::Downloading(_) => return words::downloading().to_owned(),
        Phase::Ready(..) => return words::ready().to_owned(),
        Phase::Opened(r) => return words::opened(&r.version),
        Phase::Failed(_, e) => return format!("{}: {e}", words::failed()),
        Phase::Quiet => {}
    }
    if u.looking.is_some() {
        return words::looking().to_owned();
    }
    match &u.looked {
        Some(Err(e)) => format!("{}: {e}", words::failed()),
        Some(Ok(())) => words::up_to_date().to_owned(),
        None => words::not_yet().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, assets: &[&str]) -> Value {
        json!({
            "tag_name": tag,
            "html_url": format!("https://example.test/{tag}"),
            "draft": false,
            "prerelease": false,
            "assets": assets.iter().map(|a| json!({"browser_download_url": format!("https://example.test/{a}")})).collect::<Vec<_>>(),
        })
    }

    #[test]
    fn the_newest_desktop_release_with_an_image_for_this_processor_is_offered() {
        let list = json!([
            release("v0.7.0", &["codezal-arm64.tar.gz"]),
            release(
                "desktop-v2.1.0",
                &["Codezal-2.1.0-arm64.dmg", "Codezal-2.1.0-x64.dmg"]
            ),
            release("desktop-v2.3.0", &["Codezal-2.3.0-x64.dmg"]),
            release("desktop-v2.2.0", &["Codezal-2.2.0-arm64.dmg"]),
            release("desktop-v2.0.0", &["Codezal-2.0.0-arm64.dmg"]),
        ]);
        let r = newest(&list, "2.0.0", "-arm64.dmg").unwrap();
        assert_eq!(r.version, "2.2.0");
        assert_eq!(r.asset, "https://example.test/Codezal-2.2.0-arm64.dmg");
        assert_eq!(r.page, "https://example.test/desktop-v2.2.0");
        assert_eq!(newest(&list, "2.3.0", "-x64.dmg"), None);
        assert_eq!(newest(&list, "2.2.0", "-arm64.dmg"), None);
    }

    #[test]
    fn each_system_is_offered_its_own_package_and_no_other() {
        let list = json!([release(
            "desktop-v2.2.0",
            &[
                "Codezal-2.2.0-arm64.dmg",
                "Codezal-2.2.0-x64.dmg",
                "Codezal-2.2.0-windows-x64.zip",
                "Codezal-2.2.0-linux-x64.tar.gz",
                "Codezal-2.2.0-linux-x86_64.AppImage",
            ]
        )]);
        let asset = |suffix: &str| newest(&list, "2.1.0", suffix).map(|r| r.asset);
        let url = |name: &str| Some(format!("https://example.test/{name}"));
        assert_eq!(asset("-arm64.dmg"), url("Codezal-2.2.0-arm64.dmg"));
        assert_eq!(asset("-x64.dmg"), url("Codezal-2.2.0-x64.dmg"));
        assert_eq!(
            asset("-windows-x64.zip"),
            url("Codezal-2.2.0-windows-x64.zip")
        );
        assert_eq!(
            asset("-linux-x64.tar.gz"),
            url("Codezal-2.2.0-linux-x64.tar.gz")
        );
        assert_eq!(
            asset("-linux-x86_64.AppImage"),
            url("Codezal-2.2.0-linux-x86_64.AppImage")
        );
        // A release made before there were Windows and Linux packages offers them nothing.
        let mac_only = json!([release("desktop-v2.2.0", &["Codezal-2.2.0-arm64.dmg"])]);
        assert_eq!(newest(&mac_only, "2.1.0", "-windows-x64.zip"), None);
        assert_eq!(newest(&mac_only, "2.1.0", "-linux-x64.tar.gz"), None);
    }

    #[test]
    fn this_system_asks_for_a_package_the_scripts_make() {
        let made = [
            "-arm64.dmg",
            "-x64.dmg",
            "-windows-x64.zip",
            "-linux-x64.tar.gz",
            "-linux-x86_64.AppImage",
        ];
        assert!(made.contains(&suffix()), "{}", suffix());
    }

    #[test]
    fn a_shared_v_release_with_a_window_package_is_offered() {
        let list = json!([
            release("desktop-v2.1.0", &["Codezal-2.1.0-arm64.dmg"]),
            release(
                "v2.3.0",
                &["Codezal-2.3.0-arm64.dmg", "Codezal-2.3.0-windows-x64.zip"]
            ),
        ]);
        let r = newest(&list, "2.2.0", "-arm64.dmg").unwrap();
        assert_eq!(r.version, "2.3.0");
        assert_eq!(r.asset, "https://example.test/Codezal-2.3.0-arm64.dmg");
        assert_eq!(r.page, "https://example.test/v2.3.0");
        let r = newest(&list, "2.2.0", "-windows-x64.zip").unwrap();
        assert_eq!(
            r.asset,
            "https://example.test/Codezal-2.3.0-windows-x64.zip"
        );
    }

    #[test]
    fn a_v_release_without_a_window_package_is_passed_over() {
        // A command line release from before the shared version: higher tags, no package for the window.
        let list = json!([
            release("v0.7.0", &["codezal-darwin-arm64.tgz"]),
            release("v9.0.0", &["codezal-darwin-arm64.tgz"]),
            release("desktop-v2.2.0", &["Codezal-2.2.0-arm64.dmg"]),
        ]);
        let r = newest(&list, "2.1.0", "-arm64.dmg").unwrap();
        assert_eq!(r.version, "2.2.0");
        assert_eq!(newest(&list, "2.2.0", "-arm64.dmg"), None);
    }

    #[test]
    fn the_release_under_both_tags_is_offered_once_and_nothing_below_the_running_version() {
        let list = json!([
            release("v2.2.0", &["Codezal-2.2.0-arm64.dmg"]),
            release("desktop-v2.2.0", &["Codezal-2.2.0-arm64.dmg"]),
            release("v2.0.0", &["Codezal-2.0.0-arm64.dmg"]),
        ]);
        assert_eq!(
            newest(&list, "2.1.0", "-arm64.dmg").unwrap().version,
            "2.2.0"
        );
        assert_eq!(newest(&list, "2.2.0", "-arm64.dmg"), None);
        assert_eq!(newest(&list, "2.3.0", "-arm64.dmg"), None);
    }

    #[test]
    fn drafts_pre_releases_and_odd_versions_are_not_offered() {
        let mut draft = release("desktop-v3.0.0", &["Codezal-3.0.0-arm64.dmg"]);
        draft["draft"] = json!(true);
        let mut pre = release("desktop-v2.9.0", &["Codezal-2.9.0-arm64.dmg"]);
        pre["prerelease"] = json!(true);
        let odd = release("desktop-v2.8.0-beta", &["Codezal-2.8.0-beta-arm64.dmg"]);
        assert_eq!(
            newest(&json!([draft, pre, odd]), "2.0.0", "-arm64.dmg"),
            None
        );
        assert_eq!(parse("2.10.1"), Some((2, 10, 1)));
        assert!(parse("2.10.1") > parse("2.9.9"));
        assert_eq!(parse("2.1"), None);
        assert_eq!(parse("2.1.0.4"), None);
    }
}
