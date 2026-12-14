//! A file a turn changed, opened from the changed-files card under the turn: the turn's diff of that file, shown
//! at the panel's width instead of squeezed under the card's row in the chat.

use opencode_code_view::{DiffDocState, DiffViewer};
use rune::El;
use rune_kit::diff::{FileDiff, FileStatus};
use session_view::palette::Pal;

use serde_json::Value;

use crate::host::Host;
use crate::panel::Tab;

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
    /// Shows `patch`, the turn's change to the file at `shown`, which the turn made when `added`.
    pub fn set(&mut self, shown: &str, patch: &str, added: bool) {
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
        // The turn's own diff carries no "new file" header, so it would read as a change to a file that was there.
        if added {
            f.status = FileStatus::Added;
            f.old_path = None;
        }
        self.path = shown.to_owned();
        self.doc.set_files(vec![f]);
    }

    /// The file's name, for the tab.
    pub fn name(&self) -> &str {
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path)
    }
}

/// Opens `path`, one of the files the turn of chat `session` from prompt `from` changed, in the panel.
pub fn open(s: &mut Host, session: &str, from: &str, path: &str) {
    if s.fold.transcript.session != session {
        return;
    }
    let Some(file) = s.fold.diffs.get(from).and_then(|files| {
        files
            .iter()
            .find(|f| f.get("file").and_then(Value::as_str) == Some(path))
    }) else {
        return;
    };
    let Some(patch) = file.get("patch").and_then(Value::as_str) else {
        return;
    };
    let added = file.get("status").and_then(Value::as_str) == Some("added");
    let shown = session_view::tools::relative(path, Some(&s.cwd)).to_owned();
    s.panel.turn_file.set(&shown, patch, added);
    let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
    s.panel.show(Tab::TurnFile, &cwd, wake.as_ref());
}

pub fn view(s: &Host, p: &Pal) -> El {
    DiffViewer::new(
        "turn-file-diff",
        |s: &Host| &s.panel.turn_file.doc,
        |s: &mut Host| &mut s.panel.turn_file.doc,
    )
    .build(s, p)
}
