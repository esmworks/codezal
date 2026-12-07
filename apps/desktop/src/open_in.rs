//! The chat's folder opened in an editor, a terminal or Finder from the chat's head bar: a button that opens it in
//! the app picked last, and beside it the list of those installed. Which are installed is asked once, off the
//! window's thread; the pick is kept with the window's preferences.

use opencode_feature_open_in::{APPS, FINDER, Launcher, SystemLauncher, label_of};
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
        let found = SystemLauncher::default().installed(&bundles);
        APPS.iter()
            .filter(|a| found.contains(&a.open_with))
            .map(|a| a.id)
            .collect()
    }));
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
    if let Err(why) = SystemLauncher::default().open(&s.cwd, bundle) {
        s.choices.error = Some(words::open_in_failed(label_of(id), &why));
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
