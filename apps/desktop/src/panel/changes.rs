//! The Changes tab: what the folder holds that its last commit does not, file by file, each opening to its diff,
//! with a way to put one file or everything back.

use opencode_code_view::{DiffDocState, DiffViewer};
use rune::{El, TextEdit, TextStyle, Tx, Waker, col, el, icon, row, text, text_input};
use rune_kit::diff::{FileDiff, FileStatus};
use session_view::palette::Pal;

use super::git::{self, Scan};
use super::work::{Pending, arrived};
use crate::host::Host;
use crate::{icons, words};

pub struct Changes {
    /// The folder the shown changes are of.
    pub cwd: Option<String>,
    scanning: Option<Pending<Scan>>,
    discarding: Option<Pending<Result<(), String>>>,
    /// Whether the folder is in git; unknown until the first look.
    pub git: Option<bool>,
    pub branch: String,
    pub doc: DiffDocState,
    /// The file (or, empty, every file) whose putting back waits for a second press.
    pub confirm: Option<String>,
    pub error: Option<String>,
    /// The commit box is open, and what is typed in it.
    pub composing: bool,
    pub message: TextEdit,
    committing: Option<Pending<Result<String, String>>>,
    /// The last commit made here: its id and message.
    pub committed: Option<(String, String)>,
}

impl Default for Changes {
    fn default() -> Self {
        Changes {
            cwd: None,
            scanning: None,
            discarding: None,
            git: None,
            branch: String::new(),
            doc: DiffDocState::new(Vec::new()),
            confirm: None,
            error: None,
            composing: false,
            message: TextEdit::new(""),
            committing: None,
            committed: None,
        }
    }
}

impl Changes {
    /// Looks again at `cwd`, unless a look is already on its way.
    pub fn refresh(&mut self, cwd: &str, wake: Option<&Waker>) {
        if self.scanning.is_some() && self.cwd.as_deref() == Some(cwd) {
            return;
        }
        if self.cwd.as_deref() != Some(cwd) {
            *self = Changes::default();
            self.cwd = Some(cwd.to_owned());
        }
        let dir = cwd.to_owned();
        self.scanning = Some(Pending::spawn(wake, move || git::scan(&dir)));
    }

    pub fn busy(&self) -> bool {
        self.scanning.is_some() || self.discarding.is_some() || self.committing.is_some()
    }

    /// Takes in what the threads found; true when anything changed.
    pub fn poll(&mut self, wake: Option<&Waker>) -> bool {
        let mut changed = false;
        if let Some(done) = arrived(&mut self.committing) {
            match done {
                Ok(id) => {
                    self.committed = Some((id, self.message.text.trim().to_owned()));
                    self.message = TextEdit::new("");
                    self.composing = false;
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
            if let Some(cwd) = self.cwd.clone() {
                self.refresh(&cwd, wake);
            }
            changed = true;
        }
        if let Some(done) = arrived(&mut self.discarding) {
            self.error = done.err();
            if let Some(cwd) = self.cwd.clone() {
                self.refresh(&cwd, wake);
            }
            changed = true;
        }
        if let Some(scan) = arrived(&mut self.scanning) {
            self.take(scan);
            changed = true;
        }
        changed
    }

    fn take(&mut self, scan: Scan) {
        self.git = Some(scan.git);
        self.branch = scan.branch;
        let mut files = rune_kit::diff::parse(&scan.patch);
        for (path, text) in &scan.untracked {
            let mut f = FileDiff::from_texts(path.clone(), "", text);
            f.status = FileStatus::Added;
            f.old_path = None;
            files.push(f);
        }
        files.sort_by(|a, b| a.path().cmp(b.path()));
        // Each file starts as one row; pressing it opens its diff.
        let open: Vec<String> = self
            .doc
            .files()
            .iter()
            .enumerate()
            .filter(|&(i, _)| !self.doc.collapsed(i))
            .map(|(_, f)| f.path().to_owned())
            .collect();
        self.doc.set_files(files);
        let collapsed: Vec<bool> = self
            .doc
            .files()
            .iter()
            .map(|f| !open.iter().any(|p| p == f.path()))
            .collect();
        for (i, c) in collapsed.into_iter().enumerate() {
            self.doc.set_collapsed(i, c);
        }
    }

    fn discard(&mut self, path: Option<String>, wake: Option<&Waker>) {
        let Some(cwd) = self.cwd.clone() else { return };
        self.confirm = None;
        // A renamed file goes back under its old name too.
        let paths: Vec<String> = match path {
            None => Vec::new(),
            Some(p) => {
                let old = self
                    .doc
                    .files()
                    .iter()
                    .find(|f| f.path() == p)
                    .and_then(|f| f.old_path.clone())
                    .filter(|o| *o != p);
                std::iter::once(p).chain(old).collect()
            }
        };
        self.discarding = Some(Pending::spawn(wake, move || git::discard(&cwd, &paths)));
    }

    fn commit(&mut self, wake: Option<&Waker>) {
        let message = self.message.text.trim().to_owned();
        let Some(cwd) = self.cwd.clone() else { return };
        if message.is_empty() || self.committing.is_some() {
            return;
        }
        self.committing = Some(Pending::spawn(wake, move || git::commit(&cwd, &message)));
    }

    pub fn totals(&self) -> (usize, usize) {
        self.doc
            .files()
            .iter()
            .fold((0, 0), |(a, d), f| (a + f.additions(), d + f.deletions()))
    }
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

fn quiet_button(p: &Pal, key: impl Into<String>, label: &str) -> El {
    row()
        .key(key)
        .h(26.0)
        .px(8.0)
        .radius(6.0)
        .center_y()
        .hover(p.hover)
        .child(
            text(label.to_owned())
                .font(style(12.0, 400.0))
                .color(p.muted),
        )
}

/// The putting-back control: one press asks, a second does it.
fn discard_button(s: &Host, p: &Pal, key: String, target: String, label: &str) -> El {
    let armed = s.panel.changes.confirm.as_deref() == Some(target.as_str());
    let (label, color) = if armed {
        (words::confirm_discard(), p.danger)
    } else {
        (label, p.muted)
    };
    row()
        .key(key)
        .h(26.0)
        .px(8.0)
        .radius(6.0)
        .center_y()
        .hover(p.hover)
        .child(text(label.to_owned()).font(style(12.0, 500.0)).color(color))
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            let c = &mut s.panel.changes;
            if c.confirm.as_deref() == Some(target.as_str()) {
                let path = (!target.is_empty()).then(|| target.clone());
                let wake = s.waker.clone();
                s.panel.changes.discard(path, wake.as_ref());
            } else {
                c.confirm = Some(target.clone());
            }
            tx.instant();
        })
}

fn message(p: &Pal, words: &str) -> El {
    el().key("changes-empty").w_full().grow(1.0).center().child(
        text(words.to_owned())
            .font(style(13.0, 400.0))
            .color(p.faint),
    )
}

pub fn view(s: &Host, p: &Pal) -> El {
    let c = &s.panel.changes;
    let Some(git) = c.git else {
        return message(p, words::loading());
    };
    if !git {
        return message(p, words::not_git());
    }
    let (added, removed) = c.totals();
    let count = c.doc.files().len();
    let mut bar = row()
        .key("changes-bar")
        .w_full()
        .h(40.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .child(icon(&icons::BRANCH, 13.0).color(p.muted))
        .child(
            text(c.branch.clone())
                .font(style(12.5, 500.0))
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(
            text(words::files_count(count))
                .font(style(12.0, 400.0))
                .color(p.faint),
        );
    if count > 0 {
        bar = bar
            .child(
                text(format!("+{added}"))
                    .font(style(12.0, 500.0))
                    .color(p.success),
            )
            .child(
                text(format!("−{removed}"))
                    .font(style(12.0, 500.0))
                    .color(p.danger),
            );
    }
    bar = bar.child(el().grow(1.0)).child(
        quiet_button(
            p,
            "changes-refresh",
            if c.busy() {
                words::loading()
            } else {
                words::refresh()
            },
        )
        .on_press_tx(|s: &mut Host, tx: &mut Tx| {
            s.refresh_changes();
            tx.instant();
        }),
    );
    let mut page = col().key("changes").w_full().h_full().child(bar);
    if let Some(e) = &c.error {
        page = page.child(
            text(e.clone())
                .font(style(12.0, 400.0))
                .color(p.danger)
                .px(12.0)
                .py(6.0),
        );
    }
    if let Some((id, msg)) = &c.committed {
        page = page.child(
            text(words::committed(id, msg))
                .font(style(12.0, 400.0))
                .color(p.success)
                .truncate()
                .px(12.0)
                .py(6.0),
        );
    }
    if count == 0 {
        return page.child(message(p, words::clean()));
    }
    let dark = p.dark;
    let files = DiffViewer::new(
        "changes-diff",
        |s: &Host| &s.panel.changes.doc,
        |s: &mut Host| &mut s.panel.changes.doc,
    )
    .header_actions(move |s: &Host, i| {
        let p = session_view::palette::pal(dark);
        let Some(file) = s.panel.changes.doc.files().get(i) else {
            return el();
        };
        let path = file.path().to_owned();
        discard_button(s, p, format!("discard-{path}"), path, "↺")
    })
    .build(s, p);
    page.child(
        el().key("changes-files")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(files),
    )
    .child(foot(s, p))
}

/// Under the files: putting all back, and the commit box.
fn foot(s: &Host, p: &Pal) -> El {
    let c = &s.panel.changes;
    let mut foot = col()
        .key("changes-foot")
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted);
    if c.composing {
        let input = text_input(&c.message, rune::tok::type_::BODY)
            .key("commit-message")
            .label(words::commit_message())
            .color(p.text)
            .placeholder(words::commit_message(), p.faint)
            .on_edit(|s: &mut Host| &mut s.panel.changes.message)
            .on_submit(|s: &mut Host, tx: &mut Tx| {
                let wake = s.waker.clone();
                s.panel.changes.commit(wake.as_ref());
                tx.instant();
            })
            .w_full();
        foot = foot.child(
            el().key("commit-box")
                .w_full()
                .min_h(56.0)
                .padding(8.0)
                .radius(8.0)
                .fill(p.layer1)
                .border(1.0, p.border_muted)
                .child(input),
        );
    }
    let ready = !c.message.text.trim().is_empty() && c.committing.is_none();
    let commit_label = if c.committing.is_some() {
        words::committing()
    } else if c.composing {
        words::commit_now()
    } else {
        words::commit()
    };
    let commit = row()
        .key("commit")
        .h(28.0)
        .px(12.0)
        .radius(7.0)
        .center_y()
        .fill(if c.composing && ready {
            p.text
        } else {
            p.layer2
        })
        .child(
            text(commit_label.to_owned())
                .font(style(12.5, 500.0))
                .color(if c.composing && ready {
                    p.bg_base
                } else {
                    p.text
                }),
        )
        .on_press_tx(|s: &mut Host, tx: &mut Tx| {
            let c = &mut s.panel.changes;
            if !c.composing {
                c.composing = true;
                tx.focus("commit-message", false);
            } else {
                let wake = s.waker.clone();
                s.panel.changes.commit(wake.as_ref());
            }
            tx.instant();
        });
    let mut actions = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(discard_button(
            s,
            p,
            "discard-all".into(),
            String::new(),
            words::discard_all(),
        ))
        .child(el().grow(1.0));
    if c.composing {
        actions = actions.child(
            quiet_button(p, "commit-cancel", words::cancel()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.panel.changes.composing = false;
                    tx.instant();
                },
            ),
        );
    }
    foot.child(actions.child(commit))
}
