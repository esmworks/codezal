//! Diagnostics: which codezal the window runs and where its files are, to look at when something goes wrong.

use std::path::PathBuf;
use std::sync::mpsc;

use rune::{El, Tx};
use session_view::palette::Pal;

use super::view::{button, line, section, toggle, value};
use super::words;
use crate::host::Host;
use crate::update::words as uw;

#[derive(Default)]
pub struct State {
    /// What `codezal --version` said; none until it has.
    pub version: Option<String>,
    rx: Option<mpsc::Receiver<Option<String>>>,
}

/// Asks the codezal the window runs for its version, off the window's thread.
pub fn enter(s: &mut Host) {
    if s.settings.diagnostics.version.is_some() || s.settings.diagnostics.rx.is_some() {
        return;
    }
    let (send, rx) = mpsc::channel();
    let (exe, wake) = (crate::agents::codezal(), s.waker.clone());
    std::thread::spawn(move || {
        let said = crate::proc::command(exe)
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|v| v.trim().trim_start_matches("codezal ").to_owned());
        let _ = send.send(said);
        if let Some(w) = wake {
            w();
        }
    });
    s.settings.diagnostics.rx = Some(rx);
}

pub fn poll(s: &mut Host) -> bool {
    let st = &mut s.settings.diagnostics;
    let Some(rx) = &st.rx else { return false };
    match rx.try_recv() {
        Ok(v) => {
            st.version = Some(v.unwrap_or_else(|| words::unknown().to_owned()));
            st.rx = None;
            true
        }
        Err(_) => false,
    }
}

fn reveal(p: &Pal, key: &str, path: PathBuf) -> El {
    button(p, key, words::reveal()).on_press_tx(move |_s: &mut Host, tx: &mut Tx| {
        let _ = tx.reveal_path(&path);
    })
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let version = s
        .settings
        .diagnostics
        .version
        .clone()
        .unwrap_or_else(|| words::loading().to_owned());
    let exe = crate::agents::codezal();
    let mut rows = vec![
        line(
            p,
            "agent-version",
            words::agent_version(),
            None,
            value(p, version),
        ),
        line(
            p,
            "window-version",
            words::window_version(),
            None,
            value(p, env!("CARGO_PKG_VERSION")),
        ),
        line(
            p,
            "agent-program",
            words::agent_program(),
            Some(&exe.display().to_string()),
            rune::el(),
        ),
    ];
    if let Some(home) = crate::sidebar::saved::home() {
        rows.push(line(
            p,
            "home-folder",
            words::home_folder(),
            Some(&format!(
                "{} · {}",
                home.display(),
                words::home_folder_about()
            )),
            reveal(p, "reveal-home", home),
        ));
    }
    let log = crate::agent::log_file();
    rows.push(line(
        p,
        "agent-log",
        words::agent_log(),
        Some(&format!("{} · {}", log.display(), words::agent_log_about())),
        reveal(p, "reveal-log", log),
    ));
    let details = s.settings.prefs.details;
    let shadow = s.settings.prefs.shadow_review;
    let replies = vec![
        line(
            p,
            "details",
            words::details(),
            Some(words::details_about()),
            toggle(
                p,
                "details",
                details,
                true,
                move |s: &mut Host, tx: &mut Tx| {
                    super::set_prefs(s, tx, |prefs| prefs.details = !details);
                },
            ),
        ),
        line(
            p,
            "shadow-review",
            crate::review::words::setting(),
            Some(crate::review::words::setting_about()),
            toggle(
                p,
                "shadow-review",
                shadow,
                true,
                move |s: &mut Host, tx: &mut Tx| {
                    super::set_prefs(s, tx, |prefs| prefs.shadow_review = !shadow);
                },
            ),
        ),
    ];
    vec![
        section(p, "environment", words::environment(), rows),
        section(p, "replies", words::replies(), replies),
        section(p, "updates", uw::section(), updates(s, p)),
    ]
}

fn updates(s: &Host, p: &Pal) -> Vec<El> {
    let on = crate::update::enabled();
    let busy = s.update.looking();
    let check =
        button(p, "update-check", uw::check()).on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            if on && !s.update.looking() {
                crate::update::look(s);
                tx.instant();
            }
        });
    let auto = s.settings.prefs.auto_update;
    vec![
        line(
            p,
            "update-status",
            uw::section(),
            Some(&crate::update::status(s)),
            if on && !busy { check } else { rune::el() },
        ),
        line(
            p,
            "auto-update",
            uw::auto(),
            Some(uw::auto_about()),
            toggle(
                p,
                "auto-update",
                auto,
                // Off where nothing is put in place by itself; the line beside it says why.
                on && crate::update::installs_in_place(),
                move |s: &mut Host, tx: &mut Tx| {
                    super::set_prefs(s, tx, |prefs| prefs.auto_update = !auto);
                },
            ),
        ),
    ]
}
