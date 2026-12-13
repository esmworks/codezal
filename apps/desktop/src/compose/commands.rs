//! Commands the window runs itself, offered first in the composer's `/` list: a new chat, the model, the permission
//! mode and how hard the model thinks, and finding a chat to go back to. Chosen from the list, or typed out and
//! sent, they act at once instead of going to the agent as words; an agent's command of the same name gives way.

use rune::{Key, KeyEvent, Tx};

use crate::host::Host;
use crate::suggest::Command;

/// Each command's name and what the list says of it, in Turkish and English.
const LOCAL: [(&str, &str, &str); 5] = [
    ("new", "Yeni sohbet", "Start a new chat"),
    ("model", "Modeli seç", "Pick the model"),
    ("mode", "İzin kipini seç", "Pick the permission mode"),
    (
        "effort",
        "Düşünme düzeyini seç",
        "Pick how hard the model thinks",
    ),
    ("resume", "Bir sohbeti bul ve aç", "Find a chat and open it"),
];

/// The window's own commands, as the `/` list shows them.
pub fn listed() -> Vec<Command> {
    LOCAL
        .iter()
        .map(|(name, tr, en)| Command {
            name: (*name).to_owned(),
            description: crate::words::pick(tr, en).to_owned(),
            hint: None,
        })
        .collect()
}

/// Whether `name` (without its slash) is one of the window's own commands.
pub fn is_local(name: &str) -> bool {
    LOCAL.iter().any(|(n, _, _)| *n == name)
}

/// Runs the window's own command `name`; whether it was one.
pub fn run(s: &mut Host, name: &str, tx: &mut Tx) -> bool {
    match name {
        "new" => {
            s.new_session();
            tx.focus("composer", false);
        }
        "model" => crate::choices::open(s, "model", tx),
        "mode" => crate::choices::open(s, "mode", tx),
        "effort" => crate::choices::open(s, "thinking", tx),
        "resume" => crate::search::toggle(s, tx),
        _ => return false,
    }
    tx.instant();
    true
}

/// Return on a message that is only one of the window's commands runs it rather than sending it.
pub fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key != Key::Enter || ev.mods != rune::Mods::default() {
        return false;
    }
    let Some(name) = s.edit.text.trim().strip_prefix('/').map(str::to_owned) else {
        return false;
    };
    if !is_local(&name) || !s.attach.files.is_empty() {
        return false;
    }
    s.edit = rune::TextEdit::new("");
    s.edit.focused = true;
    run(s, &name, tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    #[test]
    fn a_window_command_typed_out_runs_and_is_not_sent() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.edit = rune::TextEdit::new("/new");
        let mut tx = Tx::default();
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        assert!(key(&mut s, &enter, &mut tx));
        assert_eq!(s.edit.text, "");
        assert!(s.session.is_none(), "a new chat is open");
        s.edit = rune::TextEdit::new("/init");
        assert!(
            !key(&mut s, &enter, &mut tx),
            "the agent's command goes to the agent"
        );
    }

    #[test]
    fn the_list_offers_the_window_s_commands_and_choosing_one_runs_it() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.edit = rune::TextEdit::new("/ne");
        s.edit.set_caret(3);
        s.edit.focused = true;
        let list = crate::suggest::items(&s);
        assert_eq!(list.first().map(|i| i.label.as_str()), Some("/new"));
        let mut tx = Tx::default();
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        assert!(crate::suggest::key(&mut s, &enter, &mut tx));
        assert!(s.session.is_none(), "a new chat is open");
        assert_eq!(s.edit.text, "", "the command's word is gone");
    }
}
