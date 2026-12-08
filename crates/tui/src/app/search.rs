//! Ctrl+R: finding an earlier message by words in it, so one sent long ago need not be typed again or reached
//! with ↑ one message at a time. The message found is shown in the input as the words are typed; Ctrl+R (or the
//! key `historySearch` is bound to) again goes to an older one, Enter keeps it to change or send, and Esc puts
//! back what was there before.

use super::*;

pub struct Search {
    pub query: String,
    /// The history entry shown, when one holds the words.
    found: Option<usize>,
    /// What the input held before, to put back.
    before: String,
}

impl Search {
    /// The input's title while searching; `again` is the key that goes to an older message, if one does.
    pub fn hint(&self, again: Option<&str>) -> String {
        let missing = if self.found.is_none() && !self.query.is_empty() {
            " (none)"
        } else {
            ""
        };
        let older = again.map(|k| format!("{k} older · ")).unwrap_or_default();
        format!(
            " search: {}{missing} · {older}Enter keep · Esc cancel ",
            self.query
        )
    }
}

impl App {
    pub(super) fn start_search(&mut self) {
        let before = self.composer.input.clone();
        let found = self.composer.history.find("", None);
        self.search = Some(Search {
            query: String::new(),
            found,
            before,
        });
        self.show_found();
    }

    /// A key while searching; `false` when it ends the search and should then do what it does in the input.
    pub(super) fn on_search_key(&mut self, key: &KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(search) = self.search.as_mut() else {
            return false;
        };
        match key.code {
            _ if crate::keys::current().is(Action::HistorySearch, key) => {
                let older = self.composer.history.find(&search.query, search.found);
                if older.is_some() {
                    search.found = older;
                }
            }
            KeyCode::Esc => {
                let before = std::mem::take(&mut search.before);
                self.search = None;
                self.composer.set(before);
                return true;
            }
            KeyCode::Char('c' | 'g') if ctrl => {
                let before = std::mem::take(&mut search.before);
                self.search = None;
                self.composer.set(before);
                return true;
            }
            KeyCode::Enter => {
                self.search = None;
                return true;
            }
            KeyCode::Backspace => {
                search.query.pop();
                search.found = self.composer.history.find(&search.query, None);
            }
            KeyCode::Char(c) if !ctrl => {
                search.query.push(c);
                search.found = self.composer.history.find(&search.query, None);
            }
            _ => {
                // Any other key keeps the message found and goes on as it does in the input.
                self.search = None;
                return false;
            }
        }
        self.show_found();
        true
    }

    fn show_found(&mut self) {
        let Some(search) = &self.search else {
            return;
        };
        let text = match search.found {
            Some(i) => match self.composer.history.entries().get(i) {
                Some(entry) => entry.clone(),
                None => search.before.clone(),
            },
            None => search.before.clone(),
        };
        self.composer.set(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hint_says_when_nothing_holds_the_words() {
        let s = |query: &str, found| Search {
            query: query.into(),
            found,
            before: String::new(),
        };
        assert!(s("cargo", Some(1))
            .hint(Some("Ctrl+R"))
            .starts_with(" search: cargo · Ctrl+R older"));
        assert!(s("zzz", None)
            .hint(Some("Ctrl+R"))
            .starts_with(" search: zzz (none) ·"));
        assert!(s("", None).hint(None).starts_with(" search:  · Enter keep"));
    }
}
