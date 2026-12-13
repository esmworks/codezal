//! Long text pasted into the composer stands as one token, "[42 lines pasted]", so a log or a file's worth of
//! text does not fill the box and push what is being asked out of sight. The token is deleted whole, and the text
//! it stands for goes out in its place when the message is sent.

use std::collections::HashMap;

use rune::{ClipboardContent, KeyEvent, TextEdit, Tx};

use crate::host::Host;

/// Pasted text with this many lines or more is folded.
const LINES: usize = 3;
/// Pasted text longer than this is folded, even on one line.
const CHARS: usize = 150;
const ID: &str = "paste-";

#[derive(Default)]
pub struct State {
    /// The text each token stands for, by its id.
    texts: HashMap<String, String>,
    next: u64,
}

/// ⌘V in the composer: the clipboard is read here, so long text can be folded. Files and pictures go as the
/// composer takes them anyway, and short text is typed.
pub fn key(_s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.edit_command() != Some('v') || ev.mods.shift || ev.mods.alt {
        return false;
    }
    tx.read_clipboard(|s: &mut Host, content: &ClipboardContent, tx: &mut Tx| {
        pasted(s, content, tx);
        tx.instant();
    });
    true
}

fn pasted(s: &mut Host, content: &ClipboardContent, tx: &mut Tx) {
    if session_view::composer::attachments::paste::<Host>(s, content, tx) {
        return;
    }
    let text = content.text().replace("\r\n", "\n").replace('\r', "\n");
    if text.is_empty() {
        return;
    }
    if folds(&text) {
        fold(s, text);
    } else {
        s.edit.insert(&text);
    }
    s.edit.focused = true;
}

fn lines(text: &str) -> usize {
    text.strip_suffix('\n')
        .unwrap_or(text)
        .matches('\n')
        .count()
        + 1
}

fn folds(text: &str) -> bool {
    let t = text.trim();
    lines(t) >= LINES || t.chars().count() > CHARS
}

/// Puts a token for `text` where the caret is.
fn fold(s: &mut Host, text: String) {
    let st = &mut s.compose.paste;
    st.next += 1;
    let id = format!("{ID}{}", st.next);
    let n = lines(text.trim());
    let label = if crate::words::tr() {
        format!("[{n} satır yapıştırıldı]")
    } else {
        format!("[{n} lines pasted]")
    };
    st.texts.insert(id.clone(), text);
    s.edit.insert_pill(id, &label);
}

/// What `edit` says with each token given back the text it stands for.
pub fn unfolded(s: &Host, edit: &TextEdit) -> String {
    let mut out = String::with_capacity(edit.text.len());
    let mut at = 0;
    for (range, id) in edit.pills() {
        let Some(text) = s.compose.paste.texts.get(id) else {
            continue;
        };
        out.push_str(&edit.text[at..range.start]);
        out.push_str(text);
        at = range.end;
    }
    out.push_str(&edit.text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_or_many_lined_text_is_folded_and_short_text_is_not() {
        assert!(folds("a\nb\nc"));
        assert!(folds(&"x".repeat(151)));
        assert!(!folds("one line"));
        assert!(
            !folds("a\nb\n"),
            "a closing line break is no line of its own"
        );
    }

    #[test]
    fn a_folded_paste_goes_out_whole_in_its_token_s_place() {
        let mut s = Host::for_test("/p");
        s.edit = TextEdit::new("look at ");
        s.edit.set_caret(8);
        fold(&mut s, "line 1\nline 2\nline 3".into());
        s.edit.insert(" please");
        assert!(s.edit.text.contains("3"), "{}", s.edit.text);
        assert!(!s.edit.text.contains("line 2"));
        let edit = s.edit.clone();
        assert_eq!(unfolded(&s, &edit), "look at line 1\nline 2\nline 3 please");
    }
}
