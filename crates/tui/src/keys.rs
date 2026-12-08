//! The keys of the transcript and the input that run a command, by the action they run, so that the config
//! file (`tui.keys`) can move an action to other keys and `/help` lists the keys as they are bound. Keys that
//! edit the text (moving the cursor, deleting) stay as they are: they are the ones every input line has.

use std::sync::OnceLock;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Send,
    Newline,
    Queue,
    Stop,
    Interrupt,
    Quit,
    HistorySearch,
    OpenEditor,
    PastePicture,
    CycleMode,
    ToggleDetails,
    ToggleThoughts,
    PageUp,
    PageDown,
    ScrollTop,
    ScrollBottom,
    Sessions,
    Models,
    Rewind,
}

/// An action: its name in the config file, its keys when the config names none, and what `/help` says it does.
pub struct Info {
    pub action: Action,
    pub name: &'static str,
    pub defaults: &'static [&'static str],
    pub help: &'static str,
}

/// Every action, in the order `/help` lists them. When two actions are given the same key, the earlier wins.
pub const ACTIONS: &[Info] = &[
    Info {
        action: Action::Send,
        name: "send",
        // Ctrl+Enter sent before keys could be bound, and some people's fingers still send that way.
        defaults: &["enter", "ctrl+enter"],
        help: "send; during a turn, add to it",
    },
    Info {
        action: Action::Queue,
        name: "queue",
        defaults: &["tab"],
        help: "during a turn, send after it",
    },
    Info {
        action: Action::Newline,
        name: "newline",
        // Where the terminal tells them from Enter: Alt+Enter in all but a few, Shift+Enter with the kitty
        // keyboard protocol.
        defaults: &["ctrl+j", "alt+enter", "shift+enter"],
        help: "new line (Shift+Enter where the terminal tells it from Enter)",
    },
    Info {
        action: Action::HistorySearch,
        name: "historySearch",
        defaults: &["ctrl+r"],
        help: "find an earlier message by its words",
    },
    Info {
        action: Action::OpenEditor,
        name: "openEditor",
        defaults: &["ctrl+g"],
        help: "write the message in $VISUAL or $EDITOR",
    },
    Info {
        action: Action::PastePicture,
        name: "pastePicture",
        defaults: &["ctrl+v"],
        help: "paste a picture from the clipboard",
    },
    Info {
        action: Action::CycleMode,
        name: "cycleMode",
        defaults: &["shift+tab"],
        help: "next mode: full access, auto, ask, plan",
    },
    Info {
        action: Action::Stop,
        name: "stop",
        defaults: &["esc"],
        help: "stop the turn, or clear the input; twice on an empty input, go back to an earlier message",
    },
    Info {
        action: Action::Interrupt,
        name: "interrupt",
        defaults: &["ctrl+c"],
        help: "stop the turn, clear the input, or quit",
    },
    Info {
        action: Action::Quit,
        name: "quit",
        defaults: &["ctrl+d"],
        help: "quit when the input is empty",
    },
    Info {
        action: Action::PageUp,
        name: "pageUp",
        defaults: &["pageup"],
        help: "scroll up a page (the wheel scrolls too)",
    },
    Info {
        action: Action::PageDown,
        name: "pageDown",
        defaults: &["pagedown"],
        help: "scroll down a page",
    },
    Info {
        action: Action::ScrollTop,
        name: "scrollTop",
        defaults: &["ctrl+home"],
        help: "the oldest of the transcript",
    },
    Info {
        action: Action::ScrollBottom,
        name: "scrollBottom",
        // A Mac's keyboard has no End key, and Fn with an arrow, which stands in for it, is often kept by the
        // terminal for its own scrolling. Ctrl with a letter reaches the program in every terminal there; Ctrl+L
        // asks for a clean, current screen elsewhere, so pressing it from habit lands somewhere expected. It comes
        // first, so the "Jump to latest" bar names a key that works.
        defaults: if cfg!(target_os = "macos") {
            &["ctrl+l", "ctrl+end"]
        } else {
            &["ctrl+end"]
        },
        help: "the latest of the transcript",
    },
    Info {
        action: Action::ToggleDetails,
        name: "toggleDetails",
        defaults: &["ctrl+o"],
        help: "show every call and its whole output, and thoughts whole",
    },
    Info {
        action: Action::ToggleThoughts,
        name: "toggleThoughts",
        defaults: &["ctrl+t"],
        help: "show thoughts whole, or on one line each",
    },
    Info {
        action: Action::Sessions,
        name: "sessions",
        defaults: &[],
        help: "the sessions to open, as /sessions",
    },
    Info {
        action: Action::Models,
        name: "models",
        defaults: &[],
        help: "the models to choose from, as /model",
    },
    Info {
        action: Action::Rewind,
        name: "rewind",
        defaults: &[],
        help: "go back to an earlier message, as /rewind",
    },
];

#[expect(clippy::expect_used, reason = "ACTIONS lists every Action variant")]
pub fn info(action: Action) -> &'static Info {
    ACTIONS
        .iter()
        .find(|i| i.action == action)
        .expect("every action is in ACTIONS")
}

/// A key with the modifiers held, as bindings are matched: Shift is part of a letter or Tab, not of a symbol,
/// whose character already says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    code: KeyCode,
    mods: KeyModifiers,
}

const MODS: KeyModifiers = KeyModifiers::CONTROL
    .union(KeyModifiers::ALT)
    .union(KeyModifiers::SHIFT);

impl Key {
    /// The key a terminal event is. Terminals send Shift+Tab as a key of its own and Shift+a as `A`; both are
    /// brought to the key and Shift, as the config file writes them.
    pub fn from_event(ev: &KeyEvent) -> Key {
        let mut mods = ev.modifiers & MODS;
        let code = match ev.code {
            KeyCode::BackTab => {
                mods |= KeyModifiers::SHIFT;
                KeyCode::Tab
            }
            KeyCode::Char(c) if c.is_ascii_uppercase() => {
                mods |= KeyModifiers::SHIFT;
                KeyCode::Char(c.to_ascii_lowercase())
            }
            KeyCode::Char(c) => {
                if !c.is_ascii_alphabetic() {
                    mods.remove(KeyModifiers::SHIFT);
                }
                KeyCode::Char(c)
            }
            code => code,
        };
        Key { code, mods }
    }

    /// The key as people write it: `Ctrl+R`, `Shift+Tab`, `PgUp`.
    pub fn label(&self) -> String {
        let mut out = String::new();
        for (m, name) in [
            (KeyModifiers::CONTROL, "Ctrl+"),
            (KeyModifiers::ALT, "Alt+"),
            (KeyModifiers::SHIFT, "Shift+"),
        ] {
            if self.mods.contains(m) {
                out.push_str(name);
            }
        }
        match self.code {
            KeyCode::Char(' ') => out.push_str("Space"),
            KeyCode::Char(c) => out.push(c.to_ascii_uppercase()),
            KeyCode::Enter => out.push_str("Enter"),
            KeyCode::Esc => out.push_str("Esc"),
            KeyCode::Tab => out.push_str("Tab"),
            KeyCode::Backspace => out.push_str("Backspace"),
            KeyCode::Up => out.push('↑'),
            KeyCode::Down => out.push('↓'),
            KeyCode::Left => out.push('←'),
            KeyCode::Right => out.push('→'),
            KeyCode::PageUp => out.push_str("PgUp"),
            KeyCode::PageDown => out.push_str("PgDn"),
            KeyCode::Home => out.push_str("Home"),
            KeyCode::End => out.push_str("End"),
            KeyCode::F(n) => out.push_str(&format!("F{n}")),
            other => out.push_str(&format!("{other:?}")),
        }
        out
    }
}

/// A key as the config file writes it: modifiers `ctrl`, `alt` and `shift` and a key name joined by `+`, as in
/// `ctrl+r` or `shift+enter`. Letters, digits, `enter`, `esc`, `tab`, `backspace`, `space`, the arrows `up`,
/// `down`, `left` and `right`, `pageup`, `pagedown`, `home`, `end` and `f1` to `f12` are known.
pub fn parse(s: &str) -> Result<Key, String> {
    let lower = s.trim().to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    let name = parts.pop().unwrap_or_default();
    let mut mods = KeyModifiers::NONE;
    for m in parts {
        let m = match m {
            "ctrl" | "control" => KeyModifiers::CONTROL,
            "alt" | "option" | "meta" => KeyModifiers::ALT,
            "shift" => KeyModifiers::SHIFT,
            _ => return Err(format!("`{m}` is not a modifier; use ctrl, alt or shift")),
        };
        if mods.contains(m) {
            return Err(format!("`{s}` names a modifier twice"));
        }
        mods |= m;
    }
    let mut chars = name.chars();
    let code = match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => KeyCode::Char(c),
        _ => match name {
            "enter" | "return" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "backspace" => KeyCode::Backspace,
            "space" => KeyCode::Char(' '),
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "pageup" | "pgup" => KeyCode::PageUp,
            "pagedown" | "pgdn" => KeyCode::PageDown,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            f if f.starts_with('f') => match f[1..].parse::<u8>() {
                Ok(n @ 1..=12) => KeyCode::F(n),
                _ => return Err(format!("`{name}` is not a key")),
            },
            "" => return Err(format!("`{s}` names no key")),
            _ => return Err(format!("`{name}` is not a key")),
        },
    };
    // Shift with a digit gives a symbol the terminal sends as itself, which no binding could match.
    if matches!(code, KeyCode::Char(c) if c.is_ascii_digit()) && mods.contains(KeyModifiers::SHIFT)
    {
        return Err(format!(
            "`{s}` is a symbol on most keyboards; Shift goes with letters"
        ));
    }
    Ok(Key { code, mods })
}

/// The keys of every action.
#[derive(Debug, Clone)]
pub struct Keymap {
    /// In the order of [`ACTIONS`].
    bindings: Vec<(Action, Vec<Key>)>,
}

impl Default for Keymap {
    #[expect(
        clippy::expect_used,
        reason = "the default keys are literals that parse"
    )]
    fn default() -> Self {
        Keymap {
            bindings: ACTIONS
                .iter()
                .map(|i| {
                    let keys = i
                        .defaults
                        .iter()
                        .map(|k| parse(k).expect("the default keys parse"))
                        .collect();
                    (i.action, keys)
                })
                .collect(),
        }
    }
}

impl Keymap {
    /// The keys `tui.keys` gives: an object of an action's name to a key or a list of them, which replace the
    /// action's own (an empty list leaves it without one). A key given to one action is taken from the defaults
    /// of the others. What cannot be read is said in `problems` and left out, keeping the defaults in its place.
    pub fn read(v: Option<&Value>, problems: &mut Vec<String>) -> Keymap {
        let mut map = Keymap::default();
        let entries = match v {
            None | Some(Value::Null) => return map,
            Some(Value::Object(o)) => o,
            Some(other) => {
                problems.push(format!(
                    "`tui.keys` is {other}; it is an object of keys by action"
                ));
                return map;
            }
        };
        let mut set: Vec<(Action, Vec<Key>)> = Vec::new();
        for (name, value) in entries {
            let Some(info) = ACTIONS.iter().find(|i| i.name == name) else {
                problems.push(format!(
                    "`tui.keys`: unknown action `{name}`; use {}",
                    ACTIONS
                        .iter()
                        .map(|i| i.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                continue;
            };
            let written: Vec<&Value> = match value {
                Value::Array(list) => list.iter().collect(),
                one => vec![one],
            };
            let mut keys = Vec::new();
            let mut bad = false;
            for w in written {
                match w
                    .as_str()
                    .ok_or_else(|| format!("{w} is not a key"))
                    .and_then(parse)
                {
                    Ok(k) if !keys.contains(&k) => keys.push(k),
                    Ok(_) => {}
                    Err(e) => {
                        problems.push(format!("`tui.keys.{name}`: {e}; it was left out"));
                        bad = true;
                    }
                }
            }
            // An entry with no key that could be read keeps the action's own keys rather than leaving it without.
            if bad && keys.is_empty() {
                continue;
            }
            set.push((info.action, keys));
        }
        // In the order of the actions, so that the earlier of two given the same key keeps it.
        set.sort_by_key(|(a, _)| ACTIONS.iter().position(|i| i.action == *a));
        let mut taken: Vec<(Key, Action)> = Vec::new();
        for (action, keys) in &mut set {
            keys.retain(|k| match taken.iter().find(|(t, _)| t == k) {
                Some((_, other)) => {
                    problems.push(format!(
                        "`tui.keys`: {} is given to both `{}` and `{}`; `{}` keeps it",
                        k.label(),
                        info(*other).name,
                        info(*action).name,
                        info(*other).name
                    ));
                    false
                }
                None => {
                    taken.push((*k, *action));
                    true
                }
            });
        }
        for (action, keys) in &mut map.bindings {
            match set.iter().find(|(a, _)| a == action) {
                Some((_, own)) => *keys = own.clone(),
                None => keys.retain(|k| !taken.iter().any(|(t, _)| t == k)),
            }
        }
        map
    }

    /// The action `ev` runs, if any.
    pub fn action(&self, ev: &KeyEvent) -> Option<Action> {
        let key = Key::from_event(ev);
        self.bindings
            .iter()
            .find(|(_, keys)| keys.contains(&key))
            .map(|(a, _)| *a)
    }

    /// Whether `ev` is one of `action`'s keys.
    pub fn is(&self, action: Action, ev: &KeyEvent) -> bool {
        self.keys(action).contains(&Key::from_event(ev))
    }

    pub fn keys(&self, action: Action) -> &[Key] {
        self.bindings
            .iter()
            .find(|(a, _)| *a == action)
            .map(|(_, k)| k.as_slice())
            .unwrap_or_default()
    }

    /// The first key of `action`, as people write it, for hints; `None` when it has none.
    pub fn label(&self, action: Action) -> Option<String> {
        self.keys(action).first().map(Key::label)
    }

    /// Every key of `action`, for `/help`.
    pub fn labels(&self, action: Action) -> String {
        self.keys(action)
            .iter()
            .map(Key::label)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

static KEYMAP: OnceLock<Keymap> = OnceLock::new();

/// Sets the keys for the rest of the run, once, before the first key is read.
pub fn install(map: Keymap) {
    let _ = KEYMAP.set(map);
}

/// The keys in use: the ones installed, or the defaults.
pub fn current() -> &'static Keymap {
    KEYMAP.get_or_init(Keymap::default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn keys_are_read_as_the_readme_writes_them() {
        let k = |s: &str| parse(s).map(|k| k.label());
        assert_eq!(k("ctrl+r"), Ok("Ctrl+R".into()));
        assert_eq!(k(" Shift + Enter "), Ok("Shift+Enter".into()));
        assert_eq!(k("ctrl+alt+pageup"), Ok("Ctrl+Alt+PgUp".into()));
        assert_eq!(k("f12"), Ok("F12".into()));
        assert_eq!(k("space"), Ok("Space".into()));
        assert_eq!(k("7"), Ok("7".into()));
        assert_eq!(k("esc"), Ok("Esc".into()));
        for bad in [
            "",
            "ctrl+",
            "hyper+a",
            "ctrl+ctrl+a",
            "f13",
            "f0",
            "enterr",
            "shift+1",
            "ab",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn terminal_events_match_the_keys_they_are() {
        let map = Keymap::default();
        let shift = KeyModifiers::SHIFT;
        assert_eq!(
            map.action(&ev(KeyCode::BackTab, shift)),
            Some(Action::CycleMode)
        );
        assert_eq!(
            map.action(&ev(KeyCode::BackTab, KeyModifiers::NONE)),
            Some(Action::CycleMode)
        );
        assert_eq!(
            map.action(&ev(KeyCode::Char('r'), KeyModifiers::CONTROL)),
            Some(Action::HistorySearch)
        );
        assert_eq!(
            map.action(&ev(KeyCode::Enter, shift)),
            Some(Action::Newline)
        );
        assert_eq!(
            map.action(&ev(KeyCode::Enter, KeyModifiers::NONE)),
            Some(Action::Send)
        );
        // Typing is no action, a capital letter or a symbol typed with Shift included.
        assert_eq!(
            map.action(&ev(KeyCode::Char('r'), KeyModifiers::NONE)),
            None
        );
        assert_eq!(map.action(&ev(KeyCode::Char('R'), shift)), None);
        assert_eq!(map.action(&ev(KeyCode::Char('?'), shift)), None);
        let a = parse("shift+a").unwrap();
        assert_eq!(Key::from_event(&ev(KeyCode::Char('A'), shift)), a);
        assert_eq!(
            Key::from_event(&ev(KeyCode::Char('A'), KeyModifiers::NONE)),
            a
        );
    }

    #[test]
    fn a_binding_replaces_the_actions_keys_and_takes_them_from_others() {
        let mut problems = Vec::new();
        let map = Keymap::read(
            Some(
                &json!({"historySearch": "ctrl+f", "send": ["ctrl+s", "ctrl+enter"], "newline": "enter",
                         "rewind": "ctrl+t", "quit": []}),
            ),
            &mut problems,
        );
        assert!(problems.is_empty(), "{problems:?}");
        let ctrl = KeyModifiers::CONTROL;
        assert_eq!(
            map.action(&ev(KeyCode::Char('f'), ctrl)),
            Some(Action::HistorySearch)
        );
        assert_eq!(map.action(&ev(KeyCode::Char('r'), ctrl)), None);
        assert_eq!(
            map.action(&ev(KeyCode::Enter, KeyModifiers::NONE)),
            Some(Action::Newline)
        );
        assert_eq!(map.action(&ev(KeyCode::Enter, ctrl)), Some(Action::Send));
        assert_eq!(
            map.action(&ev(KeyCode::Char('t'), ctrl)),
            Some(Action::Rewind)
        );
        assert_eq!(map.action(&ev(KeyCode::Char('d'), ctrl)), None);
        assert_eq!(map.labels(Action::Send), "Ctrl+S, Ctrl+Enter");
        assert_eq!(map.label(Action::Quit), None);
        // Actions left alone keep their keys.
        assert_eq!(map.labels(Action::Stop), "Esc");
    }

    #[test]
    fn mistakes_are_said_and_leave_the_defaults() {
        let mut problems = Vec::new();
        let map = Keymap::read(
            Some(
                &json!({"fly": "ctrl+x", "stop": "ctrl+nope", "quit": ["ctrl+q", 5],
                         "send": "ctrl+e", "newline": "ctrl+e"}),
            ),
            &mut problems,
        );
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems[0].contains("unknown action `fly`"), "{problems:?}");
        assert_eq!(map.labels(Action::Stop), "Esc");
        assert_eq!(map.labels(Action::Quit), "Ctrl+Q");
        // Given to two actions, a key stays with the one listed first.
        assert_eq!(map.labels(Action::Send), "Ctrl+E");
        assert_eq!(map.labels(Action::Newline), "");
        assert!(
            problems.iter().any(|p| p.contains("`send` keeps it")),
            "{problems:?}"
        );

        let mut problems = Vec::new();
        Keymap::read(Some(&json!("ctrl+r")), &mut problems);
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn a_mac_reaches_the_latest_without_an_end_key() {
        let map = Keymap::default();
        let ctrl = |code| KeyEvent::new(code, KeyModifiers::CONTROL);
        // Ctrl+End stays everywhere, for keyboards that have the key.
        assert_eq!(map.action(&ctrl(KeyCode::End)), Some(Action::ScrollBottom));
        let label = map.label(Action::ScrollBottom);
        if cfg!(target_os = "macos") {
            assert_eq!(
                map.action(&ctrl(KeyCode::Char('l'))),
                Some(Action::ScrollBottom)
            );
            assert_eq!(label.as_deref(), Some("Ctrl+L"));
        } else {
            assert_eq!(map.action(&ctrl(KeyCode::Char('l'))), None);
            assert_eq!(label.as_deref(), Some("Ctrl+End"));
        }
    }

    #[test]
    fn every_default_key_belongs_to_one_action() {
        let map = Keymap::default();
        let all: Vec<Key> = ACTIONS
            .iter()
            .flat_map(|i| map.keys(i.action).to_vec())
            .collect();
        for (i, k) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(k), "{}", k.label());
        }
    }
}
