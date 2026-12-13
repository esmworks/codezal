//! ↑ and ↓ in an empty composer bring back the messages sent before, newest first, and ↓ past the newest gives back
//! what was being typed. Each project keeps its own, since what was asked in one folder rarely fits another, and
//! they are kept on disk so a new window remembers them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rune::{KeyEvent, Tx};
use serde_json::{Map, Value};
use session_view::composer::history::{Entry, PromptHistory, arrow_up};

use crate::host::Host;

#[derive(Default)]
pub struct State {
    /// The messages sent in each project, by its folder.
    projects: HashMap<String, PromptHistory<String>>,
    file: Option<PathBuf>,
}

impl State {
    /// Reads what was kept in `file`, which keeps it from now on. A file that cannot be read costs the history,
    /// not the window.
    pub fn load(&mut self, file: Option<PathBuf>) {
        self.projects = file
            .as_deref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice::<Map<String, Value>>(&b).ok())
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), PromptHistory::from_json(v)))
                    .collect()
            })
            .unwrap_or_default();
        self.file = file;
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let all: Map<String, Value> = self
            .projects
            .iter()
            .map(|(k, h)| (k.clone(), h.to_json()))
            .collect();
        if let Err(e) = write(file, &Value::Object(all)) {
            eprintln!("codezal-desktop: could not keep the sent messages: {e}");
        }
    }
}

/// Written whole beside the old file and moved over it, so a crash half way leaves the old one.
fn write(file: &Path, v: &Value) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(v)?)?;
    std::fs::rename(&tmp, file)
}

/// The file the sent messages are kept in, beside the window's other state.
pub fn path() -> Option<PathBuf> {
    crate::sidebar::saved::home().map(|h| h.join("desktop-history.json"))
}

/// Notes `text`, just sent from the composer, in the open project's history.
pub fn sent(s: &mut Host, text: &str) {
    let entry = Entry {
        text: text.to_owned(),
        pills: Vec::new(),
    };
    let cwd = s.cwd.clone();
    if s.compose
        .history
        .projects
        .entry(cwd)
        .or_default()
        .add(entry, false)
    {
        s.compose.history.save();
    }
}

/// ↑ or ↓ in the composer: whether it brought back a message or what was being typed.
pub fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(up) = arrow_up(ev) else {
        return false;
    };
    let cwd = s.cwd.clone();
    let history = s.compose.history.projects.entry(cwd.clone()).or_default();
    if !history.step(&mut s.edit, &cwd, false, up) {
        return false;
    }
    tx.instant();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Key, Mods};

    fn press(s: &mut Host, key: Key) -> bool {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        key_with(s, &ev)
    }

    fn key_with(s: &mut Host, ev: &KeyEvent) -> bool {
        let mut tx = Tx::default();
        super::key(s, ev, &mut tx)
    }

    #[test]
    fn up_in_an_empty_composer_brings_back_the_messages_sent_newest_first() {
        let mut s = Host::for_test("/p");
        sent(&mut s, "first");
        sent(&mut s, "second");
        assert!(press(&mut s, Key::Up));
        assert_eq!(s.edit.text, "second");
        assert!(press(&mut s, Key::Up));
        assert_eq!(s.edit.text, "first");
        assert!(!press(&mut s, Key::Up), "nothing older");
        assert!(press(&mut s, Key::Down));
        assert_eq!(s.edit.text, "second");
        assert!(press(&mut s, Key::Down));
        assert_eq!(
            s.edit.text, "",
            "past the newest, what was typed comes back"
        );
    }

    #[test]
    fn up_in_a_composer_with_words_moves_the_caret_and_another_project_has_its_own() {
        let mut s = Host::for_test("/p");
        sent(&mut s, "in p");
        s.edit = rune::TextEdit::new("typing");
        assert!(!press(&mut s, Key::Up));
        s.edit = rune::TextEdit::new("");
        s.cwd = "/q".into();
        assert!(!press(&mut s, Key::Up), "/q has sent nothing");
    }

    #[test]
    fn what_was_sent_is_kept_on_disk() {
        let dir = std::env::temp_dir().join(format!("cz-history-{}", std::process::id()));
        let file = dir.join("desktop-history.json");
        let mut s = Host::for_test("/p");
        s.compose.history.load(Some(file.clone()));
        sent(&mut s, "kept");
        let mut again = Host::for_test("/p");
        again.compose.history.load(Some(file));
        assert!(press(&mut again, Key::Up));
        assert_eq!(again.edit.text, "kept");
        let _ = std::fs::remove_dir_all(dir);
    }
}
