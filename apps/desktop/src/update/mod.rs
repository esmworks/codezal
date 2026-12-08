//! The window's own updates. A newer `desktop-v*` release on GitHub is told on a card at the foot of the sidebar;
//! on a press, or by itself when the person asked for that, its disk image is downloaded, the app in it is copied
//! beside the running one and checked to be signed by the same team, and "Restart" puts it in the running one's
//! place and opens it. Only a window run from its app bundle updates: a build run from the source tree has no
//! bundle to replace, and says so in the settings.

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
/// The desktop app's releases are tagged apart from the command line's `v*` ones.
const TAG: &str = "desktop-v";
/// The first look waits until the window has settled; later ones come every hour, well inside GitHub's limit
/// for an address that does not sign in.
const FIRST_AFTER_MS: i64 = 20_000;
const EVERY_MS: i64 = 60 * 60 * 1000;
/// A look that failed is tried again sooner.
const RETRY_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// The disk image for this computer's processor.
    pub dmg: String,
    /// The release's page, with its notes.
    pub page: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Quiet,
    Available(Release),
    Downloading(Release),
    /// Downloaded and checked; the app waits beside the running one.
    Ready(Release, PathBuf),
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

/// Whether this window can update: run from its bundle, or pointed at other releases for a test.
pub fn enabled() -> bool {
    cfg!(target_os = "macos")
        && (crate::launch::from_bundle() || std::env::var_os(RELEASES_VAR).is_some())
}

fn releases_url() -> String {
    std::env::var(RELEASES_VAR).unwrap_or_else(|_| RELEASES.to_owned())
}

/// The suffix of this processor's disk image, as the packaging script names it.
fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    }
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
        let found = newest(&v, env!("CARGO_PKG_VERSION"), arch());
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
            if matches!(u.phase, Phase::Downloading(_) | Phase::Ready(..)) {
                return;
            }
            u.phase = Phase::Available(r);
            if s.settings.prefs.auto_update {
                download(s);
            }
        }
    }
}

/// Downloads the release on offer, or the one that failed, again.
pub fn download(s: &mut Host) {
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

/// Puts the downloaded app in the running one's place, opens it once this one has gone, and quits.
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

/// The newest release of the desktop app above `current` with a disk image for `arch`. Drafts and pre-releases
/// are not offered.
pub fn newest(releases: &Value, current: &str, arch: &str) -> Option<Release> {
    let current = parse(current)?;
    let suffix = format!("-{arch}.dmg");
    releases
        .as_array()?
        .iter()
        .filter(|r| r["draft"].as_bool() != Some(true) && r["prerelease"].as_bool() != Some(true))
        .filter_map(|r| {
            let version = r["tag_name"].as_str()?.strip_prefix(TAG)?;
            let n = parse(version)?;
            let dmg = r["assets"]
                .as_array()?
                .iter()
                .filter_map(|a| a["browser_download_url"].as_str())
                .find(|u| u.ends_with(&suffix))?;
            Some((
                n,
                Release {
                    version: version.to_owned(),
                    dmg: dmg.to_owned(),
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
                        download(s);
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
            vec![button(p, "update-restart", words::restart()).on_press_tx(restart)],
        ),
        Phase::Failed(_, e) => (
            words::failed(),
            e.clone(),
            vec![button(p, "update-retry", words::retry()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    download(s);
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
        let r = newest(&list, "2.0.0", "arm64").unwrap();
        assert_eq!(r.version, "2.2.0");
        assert_eq!(r.dmg, "https://example.test/Codezal-2.2.0-arm64.dmg");
        assert_eq!(r.page, "https://example.test/desktop-v2.2.0");
        assert_eq!(newest(&list, "2.3.0", "x64"), None);
        assert_eq!(newest(&list, "2.2.0", "arm64"), None);
    }

    #[test]
    fn drafts_pre_releases_and_odd_versions_are_not_offered() {
        let mut draft = release("desktop-v3.0.0", &["Codezal-3.0.0-arm64.dmg"]);
        draft["draft"] = json!(true);
        let mut pre = release("desktop-v2.9.0", &["Codezal-2.9.0-arm64.dmg"]);
        pre["prerelease"] = json!(true);
        let odd = release("desktop-v2.8.0-beta", &["Codezal-2.8.0-beta-arm64.dmg"]);
        assert_eq!(newest(&json!([draft, pre, odd]), "2.0.0", "arm64"), None);
        assert_eq!(parse("2.10.1"), Some((2, 10, 1)));
        assert!(parse("2.10.1") > parse("2.9.9"));
        assert_eq!(parse("2.1"), None);
        assert_eq!(parse("2.1.0.4"), None);
    }
}
