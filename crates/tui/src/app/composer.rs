//! The input line: what is typed, where the cursor is, the pastes and pictures shown in it as labels, the
//! messages typed before, and the list of commands or files open over it.

pub struct Composer {
    pub input: String,
    /// Cursor position in `input`, in chars.
    pub cursor: usize,
    /// Long pastes, shown in the input as labels.
    pub pastes: crate::paste::Pastes,
    /// Pictures, shown in the input as labels.
    pub(super) images: crate::images::Images,
    /// The messages typed before, for ↑ and ↓.
    pub(super) history: crate::history::History,
    /// The command list's selected row and the first row it shows.
    pub menu_selected: usize,
    pub menu_first: usize,
    /// Esc closed the command list; typing opens it again.
    pub(super) menu_hidden: bool,
    /// The working folder's files for `@`, once listed, and when they were last asked for: they are listed again
    /// for an `@` typed a while later, so a file made since is offered.
    pub(super) files: Option<Vec<String>>,
    pub(super) files_asked: Option<tokio::time::Instant>,
}

impl Composer {
    pub(super) fn new(history: crate::history::History, images: crate::images::Images) -> Self {
        Composer {
            input: String::new(),
            cursor: 0,
            pastes: Default::default(),
            images,
            history,
            menu_selected: 0,
            menu_first: 0,
            menu_hidden: false,
            files: None,
            files_asked: None,
        }
    }

    /// The byte where character `chars` of the input starts, or the input's end.
    pub(super) fn byte_at(&self, chars: usize) -> usize {
        self.input
            .char_indices()
            .nth(chars)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len())
    }

    /// The `@` word the cursor is in: where it starts, in bytes, and what is typed after the `@`.
    pub(super) fn mention(&self) -> Option<(usize, &str)> {
        crate::mention::token(&self.input, self.byte_at(self.cursor))
    }

    pub(super) fn insert(&mut self, c: char) {
        let at = self.byte_at(self.cursor);
        self.input.insert(at, c);
        self.cursor += 1;
    }

    pub(super) fn insert_str(&mut self, text: &str) {
        let at = self.byte_at(self.cursor);
        self.input.insert_str(at, text);
        self.cursor += text.chars().count();
    }

    /// Puts `text` in place of what was there, labels included, with the cursor at its end.
    pub(super) fn set(&mut self, text: String) {
        self.pastes.clear();
        self.input = text;
        self.cursor = self.input.chars().count();
    }

    pub(super) fn clear(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.pastes.clear();
    }

    /// The input changed: the command list opens again at its top.
    pub(super) fn reopen_menu(&mut self) {
        self.menu_hidden = false;
        self.menu_selected = 0;
        self.menu_first = 0;
    }
}

/// Editing by words and lines, so a mistyped word or line goes with one key: Ctrl+W, Ctrl+U, Ctrl+K and Alt+←→. A
/// word is a run of characters that are not spaces; a line ends at a newline, so a message of several lines is edited one line at a time.
impl Composer {
    /// The char position where the word before the cursor starts, past any spaces before the cursor.
    fn word_start(&self) -> usize {
        let chars: Vec<char> = self.input.chars().collect();
        let mut at = self.cursor;
        while at > 0 && chars.get(at - 1).is_some_and(|c| c.is_whitespace()) {
            at -= 1;
        }
        while at > 0 && chars.get(at - 1).is_some_and(|c| !c.is_whitespace()) {
            at -= 1;
        }
        at
    }

    /// The char position just past the word after the cursor.
    fn word_end(&self) -> usize {
        let chars: Vec<char> = self.input.chars().collect();
        let mut at = self.cursor;
        while chars.get(at).is_some_and(|c| c.is_whitespace()) {
            at += 1;
        }
        while chars.get(at).is_some_and(|c| !c.is_whitespace()) {
            at += 1;
        }
        at
    }

    /// Removes the chars from `from` to `to`, char positions, leaving the cursor at `from`.
    fn remove(&mut self, from: usize, to: usize) {
        let (a, b) = (self.byte_at(from), self.byte_at(to));
        self.input.replace_range(a..b, "");
        self.cursor = from;
    }

    pub(super) fn delete_word_before(&mut self) {
        let from = self.word_start();
        self.remove(from, self.cursor);
    }

    /// Removes from the start of the cursor's line to the cursor; at a line's start, the newline before it.
    pub(super) fn delete_to_line_start(&mut self) {
        let before: Vec<char> = self.input.chars().take(self.cursor).collect();
        let from = match before.iter().rposition(|c| *c == '\n') {
            Some(nl) if nl + 1 == self.cursor => nl,
            Some(nl) => nl + 1,
            None => 0,
        };
        self.remove(from, self.cursor);
    }

    /// Removes from the cursor to the end of its line; at a line's end, the newline after it.
    pub(super) fn delete_to_line_end(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let to = match chars.iter().skip(self.cursor).position(|c| *c == '\n') {
            Some(0) => self.cursor + 1,
            Some(n) => self.cursor + n,
            None => chars.len(),
        };
        let at = self.cursor;
        self.remove(at, to);
    }

    pub(super) fn word_left(&mut self) {
        self.cursor = self.word_start();
    }

    pub(super) fn word_right(&mut self) {
        self.cursor = self.word_end();
    }

    /// Moves the cursor to the start of its line, or of the message from there.
    pub(super) fn line_start(&mut self) {
        let before: Vec<char> = self.input.chars().take(self.cursor).collect();
        self.cursor = before
            .iter()
            .rposition(|c| *c == '\n')
            .map_or(0, |nl| nl + 1);
    }

    pub(super) fn line_end(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        self.cursor = chars
            .iter()
            .skip(self.cursor)
            .position(|c| *c == '\n')
            .map_or(chars.len(), |n| self.cursor + n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, cursor: usize) -> Composer {
        let mut c = Composer::new(
            crate::history::History::in_memory(&[]),
            crate::images::Images::default(),
        );
        c.input = text.into();
        c.cursor = cursor;
        c
    }

    fn shown(c: &Composer) -> String {
        let mut s: Vec<char> = c.input.chars().collect();
        s.insert(c.cursor, '|');
        s.into_iter().collect()
    }

    #[test]
    fn a_word_or_a_line_goes_with_one_key() {
        let mut c = at("git push  origin", 16);
        c.delete_word_before();
        assert_eq!(shown(&c), "git push  |");
        c.delete_word_before();
        assert_eq!(shown(&c), "git |");
        let mut c = at("çok güzel şey", 9);
        c.delete_word_before();
        assert_eq!(shown(&c), "çok | şey");
        let mut c = at("one\ntwo three", 8);
        c.delete_to_line_start();
        assert_eq!(shown(&c), "one\n|three");
        c.delete_to_line_start();
        assert_eq!(shown(&c), "one|three");
        let mut c = at("one two\nthree", 4);
        c.delete_to_line_end();
        assert_eq!(shown(&c), "one |\nthree");
        c.delete_to_line_end();
        assert_eq!(shown(&c), "one |three");
        let mut c = at("", 0);
        c.delete_word_before();
        c.delete_to_line_end();
        assert_eq!(shown(&c), "|");
    }

    #[test]
    fn the_cursor_moves_by_words_and_lines() {
        let mut c = at("ab  cd\nef gh", 0);
        c.word_right();
        assert_eq!(c.cursor, 2);
        c.word_right();
        assert_eq!(c.cursor, 6);
        c.word_right();
        assert_eq!(c.cursor, 9);
        c.word_left();
        assert_eq!(c.cursor, 7);
        c.line_end();
        assert_eq!(c.cursor, 12);
        c.line_start();
        assert_eq!(c.cursor, 7);
        c.cursor = 3;
        c.line_start();
        assert_eq!(c.cursor, 0);
    }
}
