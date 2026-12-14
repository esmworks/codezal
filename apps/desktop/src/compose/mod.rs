//! What the desktop adds to the composer: the keys it takes before the field does, and what it remembers between
//! messages and chats.

pub mod add;
pub mod chips;
pub mod commands;
pub mod drafts;
pub mod history;
pub mod paste;

use rune::{KeyEvent, Tx};

use crate::host::Host;

#[derive(Default)]
pub struct State {
    pub history: history::State,
    pub drafts: drafts::State,
    pub paste: paste::State,
}

/// A key in the composer, before the field takes it: the suggestion list's first, while it shows, then the sent
/// messages', then Escape (or Ctrl+G) stopping a running turn.
pub fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    commands::key(s, ev, tx)
        || crate::suggest::key(s, ev, tx)
        || history::key(s, ev, tx)
        || stop(s, ev, tx)
        || queue(s, ev, tx)
        || paste::key(s, ev, tx)
}

/// ⌘Return while the chat's turn runs holds the message for the turn's end instead of adding it to the turn, for
/// a next step that should not change the one under way. With no turn running it sends as Return does.
fn queue(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key != rune::Key::Enter || !(ev.mods.cmd || ev.mods.ctrl) || ev.mods.shift || ev.mods.alt
    {
        return false;
    }
    if !s.live || s.opening {
        session_view::composer::ComposerHost::composer_send(s, tx);
        return true;
    }
    let typed = paste::unfolded(s, &s.edit).trim().to_owned();
    if typed.is_empty() && !crate::attach::holds(s) {
        return true;
    }
    history::sent(s, &typed);
    let labels = crate::attach::take(s);
    let text = crate::attach::joined(&typed, labels);
    crate::alert::clear(s);
    s.steer.note = None;
    crate::steer::queue(s, text);
    s.edit = rune::TextEdit::new("");
    s.edit.focused = true;
    tx.instant();
    true
}

/// Escape or Ctrl+G while the chat's turn runs stops it, as the Stop button does, so the hand need not leave the
/// keyboard. With no turn running the key is left to the field.
fn stop(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // Escape during an input method's composition cancels the composition, not the turn.
    if !s.live || s.edit.is_composing() || !session_view::composer::is_stop_shortcut(ev) {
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
    fn command_return_holds_the_message_for_the_turn_s_end() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.live = true;
        s.edit = rune::TextEdit::new("next step");
        let mut tx = Tx::default();
        let ev = KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };
        assert!(super::key(&mut s, &ev, &mut tx));
        assert_eq!(s.edit.text, "");
        assert_eq!(crate::steer::held(&s, "a"), 1);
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
