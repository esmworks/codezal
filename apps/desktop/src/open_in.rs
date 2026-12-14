//! The chat's folder opened in an editor, a terminal or the file manager (Finder, File Explorer) from the chat's
//! head bar: a button that opens it in the app picked last, and beside it the list of those installed. Which are
//! installed is asked once, off the window's thread; the pick is kept with the window's preferences. macOS finds
//! the apps by bundle id and Windows by their install folders; Linux finds their commands on the PATH.

#[cfg(not(target_os = "linux"))]
use opencode_feature_open_in::SystemLauncher;
use opencode_feature_open_in::{APPS, FINDER, Launcher, label_of};
use rune::{El, PopupAnchor, PopupItem, PopupMenu, TextStyle, Tx, el, icon, row, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::icons;
use crate::panel::work::Pending;
use crate::words;

#[derive(Default)]
pub struct State {
    /// The ids of the apps installed, once known.
    pub apps: Option<Vec<&'static str>>,
    looking: Option<Pending<Vec<&'static str>>>,
}

/// Asks which of the apps are installed.
pub fn setup(s: &mut Host) {
    s.open_in.looking = Some(Pending::spawn(s.waker.as_ref(), || {
        let bundles: Vec<&'static str> = APPS.iter().map(|a| a.open_with).collect();
        let found = launcher().installed(&bundles);
        APPS.iter()
            .filter(|a| found.contains(&a.open_with))
            .map(|a| a.id)
            .collect()
    }));
}

/// What finds and opens the apps: the system's own on macOS and Windows.
#[cfg(not(target_os = "linux"))]
fn launcher() -> SystemLauncher {
    SystemLauncher::default()
}

/// On Linux the shared launcher finds no app and waits for the one it opens to exit, so the window has its own.
#[cfg(target_os = "linux")]
fn launcher() -> linux::OnPath {
    linux::OnPath
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use opencode_feature_open_in::{Launcher, SystemLauncher};

    /// The commands an app of the list answers to on Linux, by what the list finds it by.
    fn commands(open_with: &str) -> &'static [&'static str] {
        match open_with {
            "code" => &["code"],
            "cursor" => &["cursor"],
            // Some distributions package Zed's command under the second name.
            "zed" => &["zed", "zeditor"],
            "Sublime Text" => &["subl"],
            _ => &[],
        }
    }

    fn on_path(name: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
    }

    fn found(open_with: &str) -> Option<PathBuf> {
        commands(open_with).iter().find_map(|c| on_path(c))
    }

    /// Apps found by their commands on the PATH and started apart from the window; the folder itself opens in the
    /// file manager through the shared launcher (`xdg-open`).
    pub struct OnPath;

    impl Launcher for OnPath {
        fn installed(&self, apps: &[&'static str]) -> Vec<&'static str> {
            apps.iter()
                .copied()
                .filter(|a| found(a).is_some())
                .collect()
        }

        fn open(&self, path: &str, app: Option<&str>) -> Result<(), String> {
            let Some(app) = app else {
                return self.reveal(path);
            };
            if !Path::new(path).is_dir() {
                return Err(format!("{path} is not a folder"));
            }
            let program = found(app).ok_or_else(|| format!("{app} is not on the PATH"))?;
            let mut child = Command::new(program)
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
            // An editor's command may keep running as the editor itself; it is waited for off the window's thread
            // so it leaves no zombie when it ends.
            std::thread::spawn(move || child.wait());
            Ok(())
        }

        fn reveal(&self, path: &str) -> Result<(), String> {
            SystemLauncher::default().reveal(path)
        }
    }
}

/// Takes the list of installed apps when it has come.
pub fn tick(s: &mut Host) -> bool {
    let Some(apps) = s.open_in.looking.as_ref().and_then(Pending::take) else {
        return false;
    };
    s.open_in.looking = None;
    s.open_in.apps = Some(apps);
    true
}

/// The app the folder opens in: the one picked last while it is still installed, else Finder.
fn current(s: &Host) -> &'static str {
    let picked = s.settings.prefs.open_in.as_deref();
    let installed = s.open_in.apps.as_deref().unwrap_or_default();
    installed
        .iter()
        .copied()
        .find(|id| Some(*id) == picked)
        .unwrap_or(FINDER)
}

/// Opens the chat's folder in app `id`; Finder shows it selected in its parent.
fn open(s: &mut Host, id: &str) {
    let bundle = APPS.iter().find(|a| a.id == id).map(|a| a.open_with);
    if let Err(why) = launcher().open(&s.cwd, bundle) {
        crate::notify::problem(s, &words::open_in_failed(label_of(id)), &why);
    }
}

fn pick(s: &mut Host, id: &str) {
    s.settings.prefs.open_in = (id != FINDER).then(|| id.to_owned());
    s.settings.save();
    open(s, id);
}

fn menu(s: &mut Host, tx: &mut Tx) {
    let now = current(s);
    let mut menu = PopupMenu::new().item(
        PopupItem::new(FINDER, label_of(FINDER))
            .symbol("folder")
            .checked(now == FINDER),
    );
    let apps = s.open_in.apps.clone().unwrap_or_default();
    if !apps.is_empty() {
        menu = menu.separator();
    }
    for id in apps {
        menu = menu.item(PopupItem::new(id, label_of(id)).checked(now == id));
    }
    let at = PopupAnchor::Key("open-in-group".into());
    tx.popup_menu(menu, at, |s: &mut Host, picked, tx: &mut Tx| {
        if let Some(id) = picked {
            pick(s, id);
            tx.instant();
        }
    });
}

/// The button, for the chat's head bar.
pub fn button(s: &Host, p: &Pal) -> El {
    let now = current(s);
    let label = label_of(now);
    let open_part = row()
        .key("open-in")
        .h(28.0)
        .pl(8.0)
        .pr(6.0)
        .gap(6.0)
        .center_y()
        .radius(7.0)
        .hover(p.hover)
        .role("button")
        .label(words::open_in(label))
        .help(words::open_in(label))
        .child(icon(&icons::CODE, 14.0).color(p.muted))
        .child(
            text(label)
                .font(TextStyle::new(13.0, 500.0))
                .color(p.muted)
                .truncate(),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            open(s, now);
            tx.instant();
        });
    let more = el()
        .key("open-in-more")
        .size(20.0, 28.0)
        .center()
        .radius(7.0)
        .hover(p.hover)
        .role("button")
        .label(words::open_in_pick())
        .help(words::open_in_pick())
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(p.muted))
        .on_press_tx(menu);
    row()
        .key("open-in-group")
        .center_y()
        .child(open_part)
        .child(more)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_opens_in_the_app_picked_last_while_it_is_installed() {
        let mut s = Host::for_test(".");
        assert_eq!(current(&s), FINDER);
        s.settings.prefs.open_in = Some("zed".into());
        assert_eq!(current(&s), FINDER, "not known to be installed yet");
        s.open_in.apps = Some(vec!["vscode", "zed"]);
        assert_eq!(current(&s), "zed");
        s.open_in.apps = Some(vec!["vscode"]);
        assert_eq!(current(&s), FINDER, "removed since");
    }
}
