//! What the desktop adds to the composer: the keys it takes before the field does, and what it remembers between
//! messages and chats.

pub mod drafts;
pub mod history;

use rune::{KeyEvent, Tx};

use crate::host::Host;

#[derive(Default)]
pub struct State {
    pub history: history::State,
    pub drafts: drafts::State,
}

/// A key in the composer, before the field takes it: the suggestion list's first, while it shows, then the sent
/// messages'.
pub fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    crate::suggest::key(s, ev, tx) || history::key(s, ev, tx)
}
