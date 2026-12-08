//! The Files tab: the folder's files as a tree with git's marks, a search over their names, and the file pressed
//! shown with its syntax coloured. A narrow panel shows the tree or the file; a wide one shows both.

use std::collections::HashMap;
use std::path::Path;

use opencode_code_view::{CodeDocState, CodeViewer};
use rune::tok::type_;
use rune::{El, TextEdit, TextStyle, Tx, Waker, col, el, icon, row, text, text_input};
use rune_kit::{FileNode, FileTree, Tree, TreeItem, TreeModel};
use session_view::palette::{Pal, kit};

use super::git;
use super::work::{Pending, arrived};
use crate::host::Host;
use crate::words;

/// The most files listed; past it the tree says it was cut short.
const MAX_FILES: usize = 20_000;
/// The most of a file read to show it.
const MAX_READ: usize = 512 * 1024;
/// Folders a walk outside git skips: built output and dependencies nobody browses.
const SKIP: &[&str] = &[
    "node_modules",
    ".git",
    "dist",
    "out",
    "build",
    "release",
    ".worktrees",
    "target",
    ".next",
    ".cache",
];
/// How wide the panel must be to show the tree beside an open file.
const SIDE_BY_SIDE: f32 = 620.0;
const TREE_W: f32 = 220.0;
const RECENT: usize = 6;

/// The folder's files and git's mark on each changed one.
struct Listing {
    paths: Vec<String>,
    marks: HashMap<String, char>,
    cut: bool,
}

/// An opened file's text, or why it shows none.
enum Read {
    Text(String, bool),
    Binary(usize),
    Failed(String),
}

pub struct Files {
    /// The folder the tree is of.
    pub cwd: Option<String>,
    listing: Option<Pending<Listing>>,
    reading: Option<Pending<Read>>,
    pub tree: TreeModel<FileNode<char>>,
    pub loaded: bool,
    pub cut: bool,
    pub query: TextEdit,
    /// The file shown, relative to the folder.
    pub open: Option<String>,
    pub doc: CodeDocState,
    pub truncated: bool,
    pub recent: Vec<String>,
    /// The open file's text, for a Markdown file's preview.
    text: String,
    /// A Markdown file shows rendered rather than as its source.
    pub preview: bool,
}

impl Default for Files {
    fn default() -> Self {
        Files {
            cwd: None,
            listing: None,
            reading: None,
            tree: FileTree::new().build(Vec::<(String, char)>::new()),
            loaded: false,
            cut: false,
            query: TextEdit::new(""),
            open: None,
            doc: CodeDocState::new("", ""),
            truncated: false,
            recent: Vec::new(),
            text: String::new(),
            preview: true,
        }
    }
}

/// Every file under `cwd`: git's list when it is a repository (tracked and untracked, ignored ones left out),
/// else a walk that skips build output.
/// The files under `cwd` as the panel lists them, for the composer's `@`.
pub fn paths(cwd: &str) -> Vec<String> {
    list(cwd).paths
}

fn list(cwd: &str) -> Listing {
    let marks = git::marks(cwd);
    let git_list = std::process::Command::new("git")
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .current_dir(cwd)
        .output()
        .ok()
        .filter(|o| o.status.success());
    let mut paths: Vec<String> = match git_list {
        Some(o) => String::from_utf8_lossy(&o.stdout)
            .split('\0')
            .filter(|p| !p.is_empty())
            // A file deleted but not yet committed is still listed by git; there is nothing to show.
            .filter(|p| marks.get(*p) != Some(&'D'))
            .take(MAX_FILES + 1)
            .map(str::to_owned)
            .collect(),
        None => {
            let mut out = Vec::new();
            walk(Path::new(cwd), "", 0, &mut out);
            out
        }
    };
    let cut = paths.len() > MAX_FILES;
    paths.truncate(MAX_FILES);
    Listing { paths, marks, cut }
}

fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) {
    if depth > 12 || out.len() > MAX_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        match e.file_type() {
            Ok(t) if t.is_dir() => {
                if !SKIP.contains(&name.as_str()) {
                    walk(&e.path(), &rel, depth + 1, out);
                }
            }
            Ok(t) if t.is_file() => out.push(rel),
            _ => {}
        }
        if out.len() > MAX_FILES {
            return;
        }
    }
}

fn read(path: &Path) -> Read {
    match std::fs::read(path) {
        Ok(bytes) => {
            let head = bytes.get(..8192).unwrap_or(&bytes);
            if head.contains(&0) {
                return Read::Binary(bytes.len());
            }
            let cut = bytes.len() > MAX_READ;
            let shown = bytes.get(..MAX_READ).unwrap_or(&bytes);
            Read::Text(String::from_utf8_lossy(shown).into_owned(), cut)
        }
        Err(e) => Read::Failed(e.to_string()),
    }
}

impl Files {
    /// Lists `cwd` again, unless a listing is already on its way.
    pub fn refresh(&mut self, cwd: &str, wake: Option<&Waker>) {
        if self.cwd.as_deref() != Some(cwd) {
            *self = Files::default();
            self.cwd = Some(cwd.to_owned());
        } else if self.listing.is_some() {
            return;
        }
        let dir = cwd.to_owned();
        self.listing = Some(Pending::spawn(wake, move || list(&dir)));
        if let Some(open) = self.open.clone() {
            self.read(&open, wake);
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(l) = arrived(&mut self.listing) {
            let open_folders: Vec<String> = (0..self.tree.visible_len())
                .filter_map(|i| self.tree.visible_id(i).map(str::to_owned))
                .collect();
            self.tree = FileTree::new().build(
                l.paths
                    .iter()
                    .map(|p| (p.clone(), l.marks.get(p).copied().unwrap_or(' '))),
            );
            for id in open_folders {
                self.tree.set_expanded(&id, true);
            }
            self.cut = l.cut;
            self.loaded = true;
            self.apply_filter();
            changed = true;
        }
        if let Some(r) = arrived(&mut self.reading) {
            match r {
                Read::Text(t, cut) => {
                    self.doc.set_text(&t);
                    self.text = t;
                    self.truncated = cut;
                }
                Read::Binary(n) => self.doc.set_binary(n),
                Read::Failed(why) => self.doc.set_failed(words::read_failed().to_owned(), why),
            }
            changed = true;
        }
        changed
    }

    fn read(&mut self, rel: &str, wake: Option<&Waker>) {
        let Some(cwd) = &self.cwd else { return };
        let path = Path::new(cwd).join(rel);
        self.reading = Some(Pending::spawn(wake, move || read(&path)));
    }

    /// Shows `rel` and puts it first among the recent files.
    pub fn open_file(&mut self, rel: &str, wake: Option<&Waker>) {
        self.open = Some(rel.to_owned());
        self.doc = CodeDocState::new(rel, "");
        self.text.clear();
        self.truncated = false;
        self.recent.retain(|r| r != rel);
        self.recent.insert(0, rel.to_owned());
        self.recent.truncate(RECENT);
        self.read(rel, wake);
    }

    fn apply_filter(&mut self) {
        let q = self.query.text.trim().to_lowercase();
        if q.is_empty() {
            self.tree.clear_filter();
        } else {
            self.tree.filter(|n| n.name.to_lowercase().contains(&q));
        }
    }

    fn absolute(&self, rel: &str) -> Option<std::path::PathBuf> {
        Some(Path::new(self.cwd.as_ref()?).join(rel))
    }
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

fn mark_color(p: &Pal, mark: char) -> rune::Color {
    match mark {
        'A' | '?' => p.success,
        'D' => p.danger,
        _ => p.warning,
    }
}

fn link(p: &Pal, key: impl Into<String>, label: &str) -> El {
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

fn search(s: &Host, p: &Pal) -> El {
    let input = text_input(&s.panel.files.query, type_::BODY)
        .key("files-search")
        .label(words::search_files())
        .single_line()
        .color(p.text)
        .placeholder(words::search_files(), p.faint)
        .on_edit(|s: &mut Host| &mut s.panel.files.query)
        .on_input_change(|s: &mut Host, _tx: &mut Tx| s.panel.files.apply_filter())
        .grow(1.0);
    row()
        .key("files-search-box")
        .w_full()
        .h(32.0)
        .px(10.0)
        .radius(8.0)
        .center_y()
        .fill(p.layer2)
        .border(1.0, p.border_muted)
        .child(input)
}

fn tree(s: &Host, p: &Pal) -> El {
    let dark = p.dark;
    Tree::new(
        |s: &Host| &s.panel.files.tree,
        |s: &mut Host| &mut s.panel.files.tree,
        |n: &FileNode<char>| n.label(),
    )
    .row(move |n, r| {
        let p = session_view::palette::pal(dark);
        let item = TreeItem::file(n, r);
        match n.data {
            Some(m) if m != ' ' => item.badge(m.to_string()).label_color(mark_color(p, m)),
            _ => item,
        }
    })
    .on_select(|s: &mut Host, id: &str, tx: &mut Tx| {
        let file = s.panel.files.absolute(id).is_some_and(|p| p.is_file());
        if file {
            let wake = s.waker.clone();
            s.panel.files.open_file(id, wake.as_ref());
            tx.instant();
        }
    })
    .name(words::files())
    .build(s, kit(p))
}

/// The tree with its search, and the recent files above it while nothing is searched.
fn browser(s: &Host, p: &Pal) -> El {
    let f = &s.panel.files;
    let mut column = col()
        .key("files-browser")
        .w_full()
        .h_full()
        .gap(6.0)
        .px(8.0)
        .pt(8.0)
        .child(search(s, p));
    if f.query.text.trim().is_empty() && !f.recent.is_empty() {
        column = column.child(
            text(words::recent().to_owned())
                .font(style(12.0, 500.0))
                .color(p.faint)
                .px(6.0)
                .pt(4.0),
        );
        for r in &f.recent {
            let rel = r.clone();
            column = column.child(
                row()
                    .key(format!("recent-{r}"))
                    .w_full()
                    .h(26.0)
                    .px(6.0)
                    .gap(6.0)
                    .radius(6.0)
                    .center_y()
                    .hover(p.hover)
                    .child(icon(rune_kit::file_icon(r), 13.0).color(p.muted))
                    .child(
                        text(crate::sidebar::folder_name(r).to_owned())
                            .font(style(12.5, 400.0))
                            .color(p.text)
                            .truncate(),
                    )
                    .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                        let wake = s.waker.clone();
                        s.panel.files.open_file(&rel, wake.as_ref());
                        tx.instant();
                    }),
            );
        }
    }
    let body = if !f.loaded {
        text(words::loading().to_owned())
            .font(style(12.5, 400.0))
            .color(p.faint)
            .px(6.0)
    } else if !f.query.text.trim().is_empty() && f.tree.visible_len() == 0 {
        text(words::no_results().to_owned())
            .font(style(12.5, 400.0))
            .color(p.faint)
            .px(6.0)
    } else {
        el().key("files-tree")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(tree(s, p))
    };
    column = column.child(body);
    if f.cut {
        column = column.child(
            text(words::list_cut(MAX_FILES))
                .font(style(11.5, 400.0))
                .color(p.faint)
                .px(6.0)
                .pb(6.0),
        );
    }
    column
}

/// The open file: its path with a way back and out, then its text.
fn is_markdown(rel: &str) -> bool {
    let lower = rel.to_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".mdx")
}

fn viewer(s: &Host, p: &Pal, rel: &str, back: bool) -> El {
    let f = &s.panel.files;
    let mut head = row()
        .key("file-head")
        .w_full()
        .h(36.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted);
    if back {
        head = head.child(
            link(p, "file-back", "←").on_press_tx(|s: &mut Host, tx: &mut Tx| {
                s.panel.files.open = None;
                tx.instant();
            }),
        );
    }
    let abs = f.absolute(rel).unwrap_or_default();
    let (reveal, open, copy) = (abs.clone(), abs.clone(), abs.display().to_string());
    head = head
        .child(
            text(rel.to_owned())
                .font(style(12.5, 500.0))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(link(p, "file-open", words::open_default()).on_press_tx(
            move |_s: &mut Host, tx: &mut Tx| {
                let _ = tx.open_path(&open);
            },
        ))
        .child(link(p, "file-reveal", words::reveal()).on_press_tx(
            move |_s: &mut Host, tx: &mut Tx| {
                let _ = tx.reveal_path(&reveal);
            },
        ))
        .child(link(p, "file-copy", words::copy_path()).on_press_tx(
            move |_s: &mut Host, tx: &mut Tx| {
                tx.copy(copy.clone());
            },
        ));
    let markdown = is_markdown(rel);
    if markdown {
        let label = if f.preview {
            words::source()
        } else {
            words::preview()
        };
        head = head.child(link(p, "file-preview", label).on_press_tx(
            |s: &mut Host, tx: &mut Tx| {
                s.panel.files.preview = !s.panel.files.preview;
                tx.instant();
            },
        ));
    }
    let mut page = col().key("file-view").w_full().h_full().child(head);
    if f.truncated {
        page = page.child(
            text(words::file_cut())
                .font(style(11.5, 400.0))
                .color(p.faint)
                .px(12.0)
                .py(4.0),
        );
    }
    if markdown && f.preview && !f.text.is_empty() {
        return page.child(
            el().key("file-markdown")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    el().w_full().padding(16.0).child(
                        rune_kit::markdown::Markdown::new(f.text.clone())
                            .selectable(true)
                            .build(kit(p)),
                    ),
                ),
        );
    }
    page.child(
        el().key("file-code").w_full().grow(1.0).min_h(0.0).child(
            CodeViewer::new(
                "file-code-view",
                |s: &Host| &s.panel.files.doc,
                |s: &mut Host| &mut s.panel.files.doc,
            )
            .build(s, p),
        ),
    )
}

pub fn view(s: &Host, p: &Pal, width: f32) -> El {
    let Some(rel) = s.panel.files.open.clone() else {
        return browser(s, p);
    };
    if width < SIDE_BY_SIDE {
        return viewer(s, p, &rel, true);
    }
    row()
        .key("files-split")
        .w_full()
        .h_full()
        .child(
            el().grow(1.0)
                .h_full()
                .min_w(0.0)
                .child(viewer(s, p, &rel, true)),
        )
        .child(
            el().w(TREE_W)
                .h_full()
                .border_sides([0.0, 0.0, 0.0, 1.0], p.border_muted)
                .child(browser(s, p)),
        )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_binary_file_is_told_from_text() {
        let dir = std::env::temp_dir().join(format!("czd-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (bin, txt) = (dir.join("a.bin"), dir.join("a.txt"));
        std::fs::write(&bin, [0u8, 1, 2]).unwrap();
        std::fs::write(&txt, "hello").unwrap();
        assert!(matches!(super::read(&bin), super::Read::Binary(3)));
        assert!(matches!(super::read(&txt), super::Read::Text(ref t, false) if t == "hello"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
