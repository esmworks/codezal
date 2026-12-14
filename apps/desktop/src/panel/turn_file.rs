//! A file a turn changed, opened from the changed-files card under the turn: the turn's diff of that file, shown
//! at the panel's width instead of squeezed under the card's row in the chat.

use opencode_code_view::{DiffDocState, DiffViewer};
use rune::El;
use rune_kit::diff::FileDiff;
use session_view::palette::Pal;

use crate::host::Host;

pub struct TurnFile {
    /// The file as the chat lists it, relative to the project.
    pub path: String,
    pub doc: DiffDocState,
}

impl Default for TurnFile {
    fn default() -> Self {
        TurnFile {
            path: String::new(),
            doc: DiffDocState::new(Vec::new()),
        }
    }
}

impl TurnFile {
    /// Shows `patch`, the turn's change to the file at `shown`.
    pub fn set(&mut self, shown: &str, patch: &str) {
        // A patch that holds no hunk still names the file, so the tab reads which one it is.
        let mut f = rune_kit::diff::parse(patch)
            .into_iter()
            .next()
            .unwrap_or_else(|| FileDiff::from_texts(shown.to_owned(), "", ""));
        // The diff's own header names the file as the chat does, not by the path the agent wrote it at.
        f.new_path = Some(shown.to_owned());
        if f.old_path.is_some() {
            f.old_path = Some(shown.to_owned());
        }
        self.path = shown.to_owned();
        self.doc.set_files(vec![f]);
    }

    /// The file's name, for the tab.
    pub fn name(&self) -> &str {
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path)
    }
}

pub fn view(s: &Host, p: &Pal) -> El {
    DiffViewer::new(
        "turn-file-diff",
        |s: &Host| &s.panel.turn_file.doc,
        |s: &mut Host| &mut s.panel.turn_file.doc,
    )
    .build(s, p)
}
