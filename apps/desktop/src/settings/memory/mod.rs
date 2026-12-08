//! Memory: the notes Codezal's agent keeps across sessions, global and for the open folder's project, as the agent
//! lists them (`_codezal/memory/list`). Notes are added, changed and deleted here through the agent, which works
//! out the folders; the folder itself opens in Finder.

use rune::{El, TextEdit, Tx, col, el, row, text, text_input};
use serde_json::{Value, json};
use session_view::palette::Pal;

use super::calls::Call;
use super::view::{button, line, note, section, style};
use crate::host::Host;

pub mod words;

pub const KINDS: [&str; 4] = ["user", "feedback", "project", "reference"];

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub file: String,
    pub name: String,
    pub description: String,
    pub kind: String,
    pub body: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub dir: String,
    pub notes: Vec<Note>,
}

pub struct State {
    pub global: Folder,
    pub project: Folder,
    /// Whether the agent's configuration keeps the memory on.
    pub enabled: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// The project's notes are shown, not the global ones.
    pub project_tab: bool,
    pub search: TextEdit,
    /// The note form is open: for a new note, or for the note `editing` names.
    pub form: bool,
    pub editing: Option<String>,
    pub name: TextEdit,
    pub description: TextEdit,
    pub body: TextEdit,
    pub kind: &'static str,
    /// The note whose delete waits for a second press.
    pub removing: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        State {
            global: Folder::default(),
            project: Folder::default(),
            enabled: true,
            loading: false,
            error: None,
            project_tab: false,
            search: TextEdit::new(""),
            form: false,
            editing: None,
            name: TextEdit::new(""),
            description: TextEdit::new(""),
            body: TextEdit::new(""),
            kind: KINDS[0],
            removing: None,
        }
    }
}

impl State {
    fn scope(&self) -> &'static str {
        if self.project_tab {
            "project"
        } else {
            "global"
        }
    }

    fn folder(&self) -> &Folder {
        if self.project_tab {
            &self.project
        } else {
            &self.global
        }
    }
}

/// A field of an answer; null when it is missing.
fn at<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or(&Value::Null)
}

fn folder(v: &Value) -> Folder {
    let text = |n: &Value, k: &str| at(n, k).as_str().unwrap_or_default().to_owned();
    Folder {
        dir: text(v, "dir"),
        notes: at(v, "notes")
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| {
                Some(Note {
                    file: at(n, "file").as_str()?.to_owned(),
                    name: text(n, "name"),
                    description: text(n, "description"),
                    kind: text(n, "type"),
                    body: text(n, "body"),
                })
            })
            .collect(),
    }
}

pub fn enter(s: &mut Host) {
    s.settings.memory.loading = true;
    s.settings.memory.removing = None;
    let cwd = s.cwd.clone();
    super::call(s, Call::MemoryList { cwd });
}

pub fn listed(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.memory;
    st.loading = false;
    match r {
        Ok(v) => {
            st.global = folder(at(&v, "global"));
            st.project = folder(at(&v, "project"));
            st.enabled = at(&v, "enabled").as_bool() != Some(false);
            st.error = None;
        }
        Err(e) => st.error = Some(e),
    }
}

/// A note was saved or deleted: the form closes and the list is read again.
pub fn changed(s: &mut Host, r: Result<Value, String>) {
    match r {
        Ok(_) => {
            s.settings.memory.form = false;
            s.settings.memory.editing = None;
            enter(s);
        }
        Err(e) => s.settings.memory.error = Some(e),
    }
}

fn open_form(s: &mut Host, note: Option<&Note>) {
    let st = &mut s.settings.memory;
    st.form = true;
    st.error = None;
    st.editing = note.map(|n| n.file.clone());
    st.name = TextEdit::new(note.map(|n| n.name.clone()).unwrap_or_default());
    st.description = TextEdit::new(note.map(|n| n.description.clone()).unwrap_or_default());
    st.body = TextEdit::new(note.map(|n| n.body.clone()).unwrap_or_default());
    st.kind = note
        .and_then(|n| KINDS.iter().find(|k| **k == n.kind))
        .copied()
        .unwrap_or(KINDS[0]);
}

fn save(s: &mut Host) {
    let st = &mut s.settings.memory;
    let name = st.name.text.trim().to_owned();
    if name.is_empty() {
        st.error = Some(words::need_name().to_owned());
        return;
    }
    let mut params = json!({
        "cwd": s.cwd,
        "scope": st.scope(),
        "name": name,
        "description": st.description.text.trim(),
        "type": st.kind,
        "body": st.body.text.trim(),
    });
    if let (Some(file), Some(fields)) = (&st.editing, params.as_object_mut()) {
        fields.insert("file".into(), json!(file));
    }
    super::call(s, Call::MemorySave { params });
}

fn remove(s: &mut Host, file: String) {
    let st = &mut s.settings.memory;
    if st.removing.as_deref() != Some(file.as_str()) {
        st.removing = Some(file);
        return;
    }
    st.removing = None;
    let params = json!({ "cwd": s.cwd, "scope": st.scope(), "file": file });
    super::call(s, Call::MemoryRemove { params });
}

/// Whether a note answers a search, by any of its words.
fn found(n: &Note, query: &str) -> bool {
    let query = super::fold(query);
    let query = query.trim();
    query.is_empty()
        || super::fold(&format!("{} {} {}", n.name, n.description, n.body)).contains(query)
}

fn tab(p: &Pal, key: &str, label: &str, on: bool) -> El {
    let t = row()
        .key(key.to_owned())
        .h(30.0)
        .px(13.0)
        .radius(9.0)
        .center()
        .child(
            text(label.to_owned())
                .font(style(13.0, if on { 600.0 } else { 400.0 }))
                .color(if on { p.text } else { p.muted }),
        );
    if on {
        t.fill(p.layer2).border(1.0, p.border)
    } else {
        t.hover(p.hover)
    }
}

fn input(
    p: &Pal,
    edit: &TextEdit,
    key: &str,
    placeholder: &str,
    field: fn(&mut Host) -> &mut TextEdit,
) -> El {
    text_input(edit, style(13.0, 400.0).lh(19.0))
        .key(key.to_owned())
        .label(placeholder.to_owned())
        .placeholder(placeholder.to_owned(), p.faint)
        .color(p.text)
        .on_edit(field)
        .w_full()
        .padding(8.0)
        .radius(9.0)
        .fill(p.bg_base)
        .border(1.0, p.border)
}

fn form(s: &Host, p: &Pal) -> El {
    let st = &s.settings.memory;
    let kinds = KINDS.iter().map(|k| {
        let k: &'static str = k;
        tab(p, &format!("memory-kind-{k}"), words::kind(k), st.kind == k).on_press_tx(
            move |s: &mut Host, tx: &mut Tx| {
                s.settings.memory.kind = k;
                tx.instant();
            },
        )
    });
    let body = text_input(&st.body, style(13.0, 400.0).lh(19.0))
        .key("memory-body")
        .label(words::body())
        .placeholder(words::body(), p.faint)
        .color(p.text)
        .on_edit(|s: &mut Host| &mut s.settings.memory.body)
        // Return breaks the line; the note is kept with the button.
        .on_submit(|s: &mut Host, tx: &mut Tx| {
            s.settings.memory.body.insert("\n");
            tx.instant();
        })
        .w_full()
        .min_h(96.0)
        .padding(8.0)
        .radius(9.0)
        .fill(p.bg_base)
        .border(1.0, p.border);
    col()
        .key("row-memory-form")
        .w_full()
        .px(18.0)
        .py(14.0)
        .gap(10.0)
        .child(input(p, &st.name, "memory-name", words::name(), |s| {
            &mut s.settings.memory.name
        }))
        .child(input(
            p,
            &st.description,
            "memory-description",
            words::description(),
            |s| &mut s.settings.memory.description,
        ))
        .child(row().gap(6.0).children(kinds))
        .child(body)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(
                    button(p, "memory-cancel", super::words::cancel()).on_press_tx(
                        |s: &mut Host, tx: &mut Tx| {
                            s.settings.memory.form = false;
                            s.settings.memory.error = None;
                            tx.instant();
                        },
                    ),
                )
                .child(button(p, "memory-save", super::words::save()).on_press_tx(
                    |s: &mut Host, tx: &mut Tx| {
                        save(s);
                        tx.instant();
                    },
                )),
        )
}

fn note_row(s: &Host, p: &Pal, n: &Note) -> El {
    let mut about = words::kind(&n.kind).to_owned();
    if !n.description.is_empty() {
        about = format!("{about} · {}", n.description);
    }
    let body: String = n.body.chars().take(240).collect();
    if !body.is_empty() {
        about = format!("{about}\n{body}");
    }
    let confirming = s.settings.memory.removing.as_deref() == Some(n.file.as_str());
    let (edit_note, file) = (n.clone(), n.file.clone());
    let controls = row()
        .gap(6.0)
        .child(
            button(p, &format!("memory-edit-{}", n.file), words::edit()).on_press_tx(
                move |s: &mut Host, tx: &mut Tx| {
                    open_form(s, Some(&edit_note));
                    tx.instant();
                },
            ),
        )
        .child(
            button(
                p,
                &format!("memory-remove-{}", n.file),
                if confirming {
                    words::delete_confirm()
                } else {
                    super::words::delete()
                },
            )
            .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                remove(s, file.clone());
                tx.instant();
            }),
        );
    line(
        p,
        &format!("memory-note-{}", n.file),
        &n.name,
        Some(&about),
        controls,
    )
}

fn project_name(cwd: &str) -> String {
    std::path::Path::new(cwd)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| cwd.to_owned())
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let st = &s.settings.memory;
    let mut out = vec![note(p, words::about())];
    if !st.enabled {
        out.push(
            text(words::off().to_owned())
                .font(style(13.0, 400.0))
                .color(p.warning),
        );
    }
    let tabs = row()
        .gap(6.0)
        .child(
            tab(p, "memory-global", words::global(), !st.project_tab).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.settings.memory.project_tab = false;
                    s.settings.memory.removing = None;
                    tx.instant();
                },
            ),
        )
        .child(
            tab(p, "memory-project", words::project(), st.project_tab).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.settings.memory.project_tab = true;
                    s.settings.memory.removing = None;
                    tx.instant();
                },
            ),
        );
    let dir = st.folder().dir.clone();
    let open = button(p, "memory-open-folder", words::open_folder()).on_press_tx(
        move |s: &mut Host, tx: &mut Tx| {
            let path = std::path::Path::new(&dir);
            match std::fs::create_dir_all(path) {
                Ok(()) => {
                    let _ = tx.open_path(path);
                }
                Err(e) => s.settings.memory.error = Some(format!("{dir}: {e}")),
            }
            tx.instant();
        },
    );
    let add = button(p, "memory-add", words::add()).on_press_tx(|s: &mut Host, tx: &mut Tx| {
        open_form(s, None);
        tx.instant();
    });
    let search = el().grow(1.0).min_w(0.0).child(input(
        p,
        &st.search,
        "memory-search",
        words::search(),
        |s| &mut s.settings.memory.search,
    ));
    out.push(
        row()
            .key("memory-bar")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(tabs)
            .child(search)
            .child(add)
            .child(open),
    );
    let about = if st.project_tab {
        words::project_about(&project_name(&s.cwd))
    } else {
        words::global_about().to_owned()
    };
    let shown: Vec<&Note> = st
        .folder()
        .notes
        .iter()
        .filter(|n| found(n, &st.search.text))
        .collect();
    let mut rows = Vec::new();
    if st.form {
        rows.push(form(s, p));
    }
    if shown.is_empty() {
        let empty = if st.loading {
            super::words::loading()
        } else if st.folder().notes.is_empty() {
            words::empty()
        } else {
            words::none_found()
        };
        rows.push(el().w_full().px(18.0).py(14.0).child(note(p, empty)));
    } else {
        rows.extend(shown.iter().map(|n| note_row(s, p, n)));
    }
    let title = format!(
        "{} · {}",
        if st.project_tab {
            words::project()
        } else {
            words::global()
        },
        words::count(st.folder().notes.len())
    );
    out.push(section(p, "memory-notes", &title, rows));
    out.push(note(p, about));
    if let Some(e) = &st.error {
        out.push(text(e.clone()).font(style(13.0, 400.0)).color(p.danger));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_read_from_the_list_and_found_by_any_of_their_words() {
        let v = json!({"enabled": false,
            "global": {"dir": "/h/memory/global", "notes": [
                {"file": "a.md", "name": "Dil", "description": "Türkçe yanıt", "type": "user", "body": "Her zaman."},
                {"name": "no file"}
            ]},
            "project": {"dir": "/h/memory/projects/p", "notes": []}});
        let mut s = Host::for_test("/p");
        listed(&mut s, Ok(v));
        let st = &s.settings.memory;
        assert!(!st.enabled);
        assert_eq!(st.global.notes.len(), 1);
        assert_eq!(st.project.dir, "/h/memory/projects/p");
        let n = &st.global.notes[0];
        assert!(found(n, "turkce") && found(n, "ZAMAN") && found(n, " ") && !found(n, "deploy"));
    }

    #[test]
    fn a_note_saved_goes_with_its_scope_and_file_and_a_delete_needs_a_second_press() {
        let mut s = Host::for_test("/p");
        s.settings.memory.project_tab = true;
        open_form(
            &mut s,
            Some(&Note {
                file: "a.md".into(),
                name: "A".into(),
                description: String::new(),
                kind: "feedback".into(),
                body: "b".into(),
            }),
        );
        assert_eq!(s.settings.memory.kind, "feedback");
        s.settings.memory.name = TextEdit::new(" ");
        save(&mut s);
        assert!(s.settings.memory.error.is_some());
        remove(&mut s, "a.md".into());
        assert_eq!(s.settings.memory.removing.as_deref(), Some("a.md"));
        remove(&mut s, "a.md".into());
        assert_eq!(s.settings.memory.removing, None);
    }
}
