//! The first open's word on the home screen: what the agent can do on this computer, where its reach is set, the
//! keys worth knowing, and a way to connect a model. Shown until the person puts it away, then never again.

use rune::{El, Tx, col, row, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::settings::view::{button, style};
use crate::settings::{self, Page};
use crate::words;

/// The card, under the home screen's composer, until it was put away.
pub fn card(s: &Host, p: &Pal) -> Option<El> {
    if s.settings.prefs.welcomed {
        return None;
    }
    let body = |t: &str| {
        text(t.to_owned())
            .font(style(13.0, 400.0))
            .color(p.muted)
            .wrap()
            .w_full()
    };
    Some(
        col()
            .key("welcome")
            .w_full()
            .max_w(680.0)
            .mt(18.0)
            .px(18.0)
            .py(16.0)
            .gap(8.0)
            .radius(12.0)
            .fill(p.layer2)
            .border(1.0, p.border_muted)
            .role("note")
            .child(
                text(words::welcome_title())
                    .font(style(15.0, 600.0))
                    .color(p.text),
            )
            .child(body(words::welcome_reach()))
            .child(body(words::welcome_keys()))
            .child(
                row()
                    .gap(8.0)
                    .pt(6.0)
                    .child(
                        button(p, "welcome-connect", words::welcome_connect()).on_press_tx(
                            |s: &mut Host, tx: &mut Tx| {
                                put_away(s);
                                settings::open_at(s, Page::Connection, tx);
                            },
                        ),
                    )
                    .child(
                        button(p, "welcome-done", words::welcome_done()).on_press_tx(
                            |s: &mut Host, tx: &mut Tx| {
                                put_away(s);
                                tx.instant();
                            },
                        ),
                    ),
            ),
    )
}

/// Someone who has chatted here before has met the window already: the first open's word is for a new one.
pub fn known(s: &mut Host) {
    if !s.settings.prefs.welcomed && !s.record.chats.is_empty() {
        put_away(s);
    }
}

fn put_away(s: &mut Host) {
    s.settings.prefs.welcomed = true;
    s.settings.save();
}
