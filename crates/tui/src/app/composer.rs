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
