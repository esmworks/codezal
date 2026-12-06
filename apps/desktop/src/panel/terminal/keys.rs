//! What a key sends to a terminal: the bytes an xterm sends for it.

use rune::{Key, KeyEvent};

/// The bytes for `ev`, or None for a key the window keeps (⌘ shortcuts, modifiers alone). `app_cursor` is the
/// mode full-screen programs switch the arrows into.
pub fn bytes(ev: &KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let m = ev.mods;
    let esc = |s: &str| Some(format!("\x1b{s}").into_bytes());
    let arrow = |c: char| {
        if app_cursor {
            esc(&format!("O{c}"))
        } else {
            esc(&format!("[{c}"))
        }
    };
    match &ev.key {
        Key::Text(t) if m.ctrl => {
            let mut chars = t.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => control(c).map(|b| vec![b]),
                _ => Some(t.clone().into_bytes()),
            }
        }
        // Off macOS, Ctrl is the shortcut key too, and a Ctrl chord comes as a command.
        Key::Command(c) if m.ctrl => control(*c).map(|b| vec![b]),
        // ⌘ chords are the window's (copy, paste, new chat).
        _ if m.cmd => None,
        // On a Mac, Option types characters (@, {, [ on many layouts) and the text is what it typed; elsewhere
        // Alt is the Meta key, sent as Escape before the key.
        Key::Text(t) if m.alt && !cfg!(target_os = "macos") => {
            Some([b"\x1b".as_slice(), t.as_bytes()].concat())
        }
        Key::Text(t) => Some(t.clone().into_bytes()),
        Key::Enter => Some(b"\r".to_vec()),
        Key::Backspace if m.alt => Some(b"\x1b\x7f".to_vec()),
        Key::Backspace => Some(b"\x7f".to_vec()),
        Key::Tab if m.shift => esc("[Z"),
        Key::Tab => Some(b"\t".to_vec()),
        Key::Escape => Some(b"\x1b".to_vec()),
        Key::Up => arrow('A'),
        Key::Down => arrow('B'),
        Key::Right if m.alt => esc("f"),
        Key::Left if m.alt => esc("b"),
        Key::Right => arrow('C'),
        Key::Left => arrow('D'),
        Key::Home => arrow('H'),
        Key::End => arrow('F'),
        Key::PageUp => esc("[5~"),
        Key::PageDown => esc("[6~"),
        Key::Insert => esc("[2~"),
        Key::Delete => esc("[3~"),
        Key::Function(n) => match n {
            1..=4 => esc(&format!("O{}", (b'P' + n - 1) as char)),
            5 => esc("[15~"),
            6..=8 => esc(&format!("[{}~", 11 + n)),
            9 | 10 => esc(&format!("[{}~", 11 + n)),
            11 | 12 => esc(&format!("[{}~", 12 + n)),
            _ => None,
        },
        _ => None,
    }
}

/// The control byte Ctrl and `c` make: Ctrl+C is 3, Ctrl+[ is Escape.
fn control(c: char) -> Option<u8> {
    match c {
        // Already a control character, as some systems deliver Ctrl chords.
        '\0'..='\x1f' => Some(c as u8),
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        '@' | ' ' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn key(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    #[test]
    fn keys_send_what_an_xterm_sends() {
        let none = Mods::default();
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let cmd = Mods {
            cmd: true,
            ..Mods::default()
        };
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        assert_eq!(
            bytes(&key(Key::Text("ls".into()), none), false),
            Some(b"ls".to_vec())
        );
        assert_eq!(bytes(&key(Key::Enter, none), false), Some(b"\r".to_vec()));
        assert_eq!(
            bytes(&key(Key::Text("c".into()), ctrl), false),
            Some(vec![3])
        );
        assert_eq!(bytes(&key(Key::Up, none), false), Some(b"\x1b[A".to_vec()));
        assert_eq!(bytes(&key(Key::Up, none), true), Some(b"\x1bOA".to_vec()));
        assert_eq!(bytes(&key(Key::Backspace, none), false), Some(vec![0x7f]));
        let meta = if cfg!(target_os = "macos") {
            b"\xe2\x88\xab".to_vec()
        } else {
            b"\x1b\xe2\x88\xab".to_vec()
        };
        // Option+B on a Mac types ∫; the terminal gets what was typed.
        assert_eq!(bytes(&key(Key::Text("∫".into()), alt), false), Some(meta));
        assert_eq!(bytes(&key(Key::Left, alt), false), Some(b"\x1bb".to_vec()));
        let ctrl_cmd = Mods {
            ctrl: true,
            cmd: true,
            ..Mods::default()
        };
        assert_eq!(
            bytes(&key(Key::Command('c'), ctrl_cmd), false),
            Some(vec![3])
        );
        assert_eq!(
            bytes(&key(Key::Function(5), none), false),
            Some(b"\x1b[15~".to_vec())
        );
        assert_eq!(
            bytes(&key(Key::Function(12), none), false),
            Some(b"\x1b[24~".to_vec())
        );
        // ⌘ chords stay the window's.
        assert_eq!(bytes(&key(Key::Command('v'), cmd), false), None);
        assert_eq!(bytes(&key(Key::Text("v".into()), cmd), false), None);
    }
}
