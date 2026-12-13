//! What is typed in a chat's composer stays with that chat: leaving it keeps the words and pictures, and opening it
//! again puts them back, so a message half written in one chat neither follows into another nor is lost. The new
//! chat on the home screen keeps its own the same way.

use std::collections::HashMap;

use opencode_kit::model::Attachment;
use rune::TextEdit;

use crate::host::Host;

#[derive(Default)]
pub struct State {
    /// What each chat's composer held when it was left, by the chat's session (the new chat's under its own key).
    kept: HashMap<String, Draft>,
}

struct Draft {
    text: String,
    caret: usize,
    files: Vec<Attachment>,
}

/// Keeps what the composer holds for chat `key`, which is being left, and empties it.
pub fn keep(s: &mut Host, key: &str) {
    let text = std::mem::take(&mut s.edit.text);
    let files = std::mem::take(&mut s.attach.files);
    let caret = s.edit.focus.min(text.len());
    s.edit = TextEdit::new("");
    if text.trim().is_empty() && files.is_empty() {
        s.compose.drafts.kept.remove(key);
        return;
    }
    s.compose
        .drafts
        .kept
        .insert(key.to_owned(), Draft { text, caret, files });
}

/// Puts back what chat `key`'s composer held when it was left, after anything already there.
pub fn restore(s: &mut Host, key: &str) {
    let Some(d) = s.compose.drafts.kept.remove(key) else {
        return;
    };
    let typed = s.edit.text.trim().to_owned();
    let (text, caret) = if typed.is_empty() {
        (d.text, d.caret)
    } else {
        let joined = format!("{}\n\n{typed}", d.text);
        let end = joined.len();
        (joined, end)
    };
    s.edit = TextEdit::new(&text);
    s.edit.set_caret(caret.min(text.len()));
    s.edit.focused = true;
    for a in d.files {
        session_view::composer::attachments::push_unique(&mut s.attach.files, a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_typed_in_a_chat_waits_for_it_and_does_not_follow_into_another() {
        let mut s = Host::for_test("/p");
        s.edit = TextEdit::new("half written");
        keep(&mut s, "a");
        assert_eq!(s.edit.text, "");
        restore(&mut s, "b");
        assert_eq!(s.edit.text, "", "chat b had nothing");
        restore(&mut s, "a");
        assert_eq!(s.edit.text, "half written");
        // Taken once: it is in the composer now, not kept twice.
        s.edit = TextEdit::new("");
        restore(&mut s, "a");
        assert_eq!(s.edit.text, "");
    }

    #[test]
    fn an_empty_composer_forgets_what_was_kept() {
        let mut s = Host::for_test("/p");
        s.edit = TextEdit::new("old");
        keep(&mut s, "a");
        keep(&mut s, "a");
        restore(&mut s, "a");
        assert_eq!(s.edit.text, "");
    }
}
