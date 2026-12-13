//! General: the theme, the language, opening at login and keeping the computer awake while the agent works.

use rune::{El, LoginItemStatus, PopupAnchor, PopupItem, PopupMenu, Tx, col, el, row, text};
use session_view::palette::Pal;

use super::prefs::Theme;
use super::view::{choice, line, section, style, toggle};
use super::words;
use crate::host::Host;

/// The languages the window speaks, by id.
const LANGUAGES: [(&str, &str); 2] = [("tr", "Türkçe"), ("en", "English")];

/// A small picture of the theme: a light or dark pane, or half of each for the system's.
fn swatch(p: &Pal, theme: Theme, current: bool) -> El {
    let light = rune::color::hex("#ffffffff").unwrap_or(p.bg_base);
    let dark = rune::color::hex("#141413ff").unwrap_or(p.bg_base);
    let pane = el().w(74.0).h(46.0).radius(8.0).clip_rounded(8.0);
    let pane = match theme {
        Theme::Light => pane.fill(light),
        Theme::Dark => pane.fill(dark),
        Theme::System => pane.child(
            row()
                .w_full()
                .h_full()
                .child(el().grow(1.0).h_full().fill(light))
                .child(el().grow(1.0).h_full().fill(dark)),
        ),
    };
    let ring = if current { p.text } else { p.border };
    col()
        .key(format!("theme-{}", words::theme_name(theme)))
        .gap(6.0)
        .center_y()
        .child(el().radius(10.0).border(2.0, ring).padding(2.0).child(pane))
        .child(
            text(words::theme_name(theme).to_owned())
                .font(style(12.5, if current { 500.0 } else { 400.0 }))
                .color(if current { p.text } else { p.muted }),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            super::set_prefs(s, tx, |prefs| prefs.theme = theme);
        })
}

fn language_name(id: Option<&str>) -> &'static str {
    match id {
        None => words::language_system(),
        Some(id) => LANGUAGES
            .iter()
            .find(|(l, _)| *l == id)
            .map_or(words::language_system(), |(_, name)| name),
    }
}

fn pick_language(s: &mut Host, tx: &mut Tx) {
    let current = s.settings.prefs.language.clone();
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("system", words::language_system()).checked(current.is_none()));
    menu = menu.separator();
    for (id, name) in LANGUAGES {
        menu = menu.item(PopupItem::new(id, name).checked(current.as_deref() == Some(id)));
    }
    tx.popup_menu(
        menu,
        PopupAnchor::Key("choose-language".into()),
        |s: &mut Host, picked, tx: &mut Tx| {
            let Some(picked) = picked else { return };
            let language = (picked != "system").then(|| picked.to_owned());
            super::set_prefs(s, tx, |prefs| prefs.language = language);
        },
    );
}

fn startup(s: &Host, p: &Pal) -> El {
    let status = s.settings.login;
    let on = matches!(
        status,
        Some(LoginItemStatus::Enabled | LoginItemStatus::RequiresApproval)
    );
    // An app run straight from its build has no bundle the system could open at login.
    let usable = matches!(
        status,
        Some(
            LoginItemStatus::Enabled
                | LoginItemStatus::Disabled
                | LoginItemStatus::RequiresApproval
        )
    );
    let about = match status {
        Some(LoginItemStatus::NotFound | LoginItemStatus::Unsupported) => {
            words::startup_unbundled()
        }
        Some(LoginItemStatus::RequiresApproval) => words::startup_approval(),
        _ => words::startup_about(),
    };
    line(
        p,
        "startup",
        words::startup(),
        Some(about),
        toggle(
            p,
            "startup",
            on,
            usable,
            move |s: &mut Host, tx: &mut Tx| {
                super::set_login(s, !on);
                tx.instant();
            },
        ),
    )
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let prefs = &s.settings.prefs;
    let themes = row().key("themes").gap(12.0).children(
        Theme::ALL
            .into_iter()
            .map(|t| swatch(p, t, prefs.theme == t)),
    );
    let awake = prefs.keep_awake;
    let notify = prefs.notify;
    let rows = vec![
        line(
            p,
            "appearance",
            words::appearance(),
            Some(words::appearance_about()),
            themes,
        ),
        startup(s, p),
        line(
            p,
            "keep-awake",
            words::keep_awake(),
            Some(words::keep_awake_about()),
            toggle(
                p,
                "keep-awake",
                awake,
                true,
                move |s: &mut Host, tx: &mut Tx| {
                    super::set_prefs(s, tx, |prefs| prefs.keep_awake = !awake);
                },
            ),
        ),
        line(
            p,
            "notify",
            words::notify(),
            Some(words::notify_about()),
            toggle(
                p,
                "notify",
                notify,
                true,
                move |s: &mut Host, tx: &mut Tx| {
                    super::set_prefs(s, tx, |prefs| prefs.notify = !notify);
                },
            ),
        ),
        line(
            p,
            "language",
            words::language(),
            Some(words::language_about()),
            choice(
                p,
                "choose-language",
                language_name(prefs.language.as_deref()),
            )
            .on_press_tx(pick_language),
        ),
    ];
    let mut out = vec![
        section(p, "app", words::app(), rows),
        section(
            p,
            "chats",
            super::picked::words::chats(),
            vec![
                super::picked::auto_title(s, p),
                crate::worktree::setting_line(s, p),
            ],
        ),
    ];
    out.extend(super::picked::error(s, p));
    out
}
