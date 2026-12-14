//! What a finished reply offers beside its Copy: branching the chat to go on from that reply in a new chat, with
//! the conversation up to and including it. A prompt's own row branches before the prompt instead (see
//! [`crate::prompts`]).

use rune::{El, Tx, icon};
use session_view::palette::Pal;
use session_view::timeline::user_menu_button;

use crate::host::Host;
use crate::{icons, words};

pub fn view(s: &Host, p: &Pal, session: &str, reply: &str) -> Vec<El> {
    if s.session.as_deref() != Some(session) || crate::prompts::after_reply(s, reply).is_none() {
        return Vec::new();
    }
    let id = reply.to_owned();
    vec![
        user_menu_button(
            p,
            format!("reply-fork-{reply}"),
            words::fork_after_reply(),
            false,
        )
        .help(words::fork_after_reply())
        .child(icon(&icons::FORK, 14.0).color(p.icon_muted))
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| crate::prompts::branch_after(s, &id, tx)),
    ]
}

/// What [`view`] shows turns on, for a finished reply's footer to be built again.
pub fn version(s: &Host) -> u64 {
    crate::prompts::stamp(s)
}
