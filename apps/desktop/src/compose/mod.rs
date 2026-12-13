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
/// messages', then Escape (or Ctrl+G) stopping a running turn.
pub fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    crate::suggest::key(s, ev, tx) || history::key(s, ev, tx) || stop(s, ev, tx)
}

/// Escape or Ctrl+G while the chat's turn runs stops it, as the Stop button does, so the hand need not leave the
/// keyboard. With no turn running the key is left to the field.
fn stop(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.live || !session_view::composer::is_stop_shortcut(ev) {
        return false;
    }
    session_view::composer::ComposerHost::composer_stop(s, tx);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Key, Mods};

    fn press(s: &mut Host, key: Key) -> bool {
        let mut tx = Tx::default();
        super::key(
            s,
            &KeyEvent {
                key,
                mods: Mods::default(),
            },
            &mut tx,
        )
    }

    #[test]
    fn escape_stops_a_running_turn_and_is_left_alone_otherwise() {
        let mut s = Host::for_test("/p");
        assert!(!press(&mut s, Key::Escape), "nothing runs");
        s.session = Some("a".into());
        s.live = true;
        assert!(press(&mut s, Key::Escape), "a running turn is stopped");
        s.live = false;
        assert!(!press(&mut s, Key::Escape));
    }
}
