//! The column on the left: a new chat, and the chats kept for each project, so going back to one is a single
//! press. Each project shows its newest few and folds the rest behind a line that opens them.

use std::path::Path;

use rune::{El, FileDialogOptions, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use crate::host::Host;
use crate::{icons, words};

pub const WIDTH: f32 = 290.0;

/// How many chats a project shows before the rest is asked for: enough for the work in hand, few enough that
/// every project stays in view.
const SHOWN: usize = 5;

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

/// The last part of a folder's path, which is how people name their projects.
pub fn folder_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(path)
}

/// The project a folder belongs to: a worktree made for one task counts as the project it was made from.
fn project_of(cwd: &str) -> &str {
    for mark in ["/.claude/worktrees/", "/.worktrees/"] {
        if let Some(i) = cwd.find(mark) {
            return &cwd[..i];
        }
    }
    cwd
}

/// A folder worth listing: it is still there, and it is not one a tool made for a run and left in the temporary
/// folder.
pub fn kept(path: &str) -> bool {
    let tmp = std::env::temp_dir();
    let p = Path::new(path);
    p.is_dir() && !p.starts_with(&tmp)
}

/// What an open chat is called before its first message names it.
const UNTITLED: &str = "…";

fn is_untitled(r: &Row) -> bool {
    r.title == UNTITLED
}

/// A chat as the list shows it.
#[derive(Debug, PartialEq)]
struct Row<'a> {
    id: &'a str,
    title: &'a str,
    cwd: &'a str,
    /// Seconds since it last changed.
    age: Option<i64>,
}

#[derive(Debug, PartialEq)]
struct Project<'a> {
    path: &'a str,
    rows: Vec<Row<'a>>,
}

/// The chats worth going back to, by project, most recently changed first as the agent lists them; projects in
/// the order of their newest chat, the one open in the window always among them. A chat that never got a message
/// has no title and nothing in it, so it is left out unless it is the open one.
fn projects<'a>(
    sessions: &'a [Value],
    current: &'a str,
    open: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
    keep: impl Fn(&str) -> bool,
) -> Vec<Project<'a>> {
    let mut out: Vec<Project<'a>> = Vec::new();
    for v in sessions {
        let (Some(id), Some(cwd)) = (v["sessionId"].as_str(), v["cwd"].as_str()) else {
            continue;
        };
        let title = v["title"].as_str().filter(|t| !t.trim().is_empty());
        if title.is_none() && open != Some(id) {
            continue;
        }
        let path = project_of(cwd);
        if path != current && !keep(path) {
            continue;
        }
        let age = v["updatedAt"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| (now - t.with_timezone(&chrono::Utc)).num_seconds());
        let row = Row {
            id,
            title: title.unwrap_or(UNTITLED),
            cwd,
            age,
        };
        match out.iter_mut().find(|p| p.path == path) {
            Some(p) => p.rows.push(row),
            None => out.push(Project {
                path,
                rows: vec![row],
            }),
        }
    }
    if !out.iter().any(|p| p.path == current) {
        out.insert(
            0,
            Project {
                path: current,
                rows: Vec::new(),
            },
        );
    }
    out
}

/// The rows a project shows: its newest few unless opened, and the open chat wherever it falls.
fn visible<'a, 'b>(rows: &'b [Row<'a>], expanded: bool, open: Option<&str>) -> Vec<&'b Row<'a>> {
    if expanded || rows.len() <= SHOWN {
        return rows.iter().collect();
    }
    let mut shown: Vec<_> = rows[..SHOWN].iter().collect();
    if let Some(r) = rows[SHOWN..].iter().find(|r| Some(r.id) == open) {
        shown.push(r);
    }
    shown
}

/// How many chats and projects there are to go back to, for the line under the home screen's composer.
pub fn counts(s: &Host) -> (usize, usize) {
    let list = projects(&s.sessions, &s.cwd, None, chrono::Utc::now(), kept);
    let chats = list.iter().map(|p| p.rows.len()).sum();
    (chats, list.iter().filter(|p| !p.rows.is_empty()).count())
}

fn section_label(p: &Pal, name: &str, path: String) -> El {
    row()
        .key(format!("project-{path}"))
        .w_full()
        .px(10.0)
        .pt(14.0)
        .pb(4.0)
        .child(
            text(name.to_owned())
                .font(style(12.5, 500.0))
                .color(p.faint)
                .truncate(),
        )
        // A project's name starts a new chat in it.
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            s.new_session();
            s.cwd = path.clone();
            tx.focus("composer", false);
            tx.instant();
        })
}

fn chat_row(s: &Host, p: &Pal, r: &Row) -> El {
    let open = s.session.as_deref() == Some(r.id);
    let (id, cwd) = (r.id.to_owned(), r.cwd.to_owned());
    // The agent names a new chat after the list was read; the open one takes the name as it arrives.
    let title = match s.fold.borrow().title.clone() {
        Some(t) if open && is_untitled(r) => t,
        _ => r.title.to_owned(),
    };
    let mut line = row()
        .key(format!("session-{id}"))
        .w_full()
        .h(30.0)
        .pl(18.0)
        .pr(8.0)
        .gap(8.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .child(
            text(title)
                .font(style(13.0, 400.0))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if let Some(age) = r.age {
        line = line.child(
            text(words::ago(age))
                .font(style(11.0, 400.0))
                .color(if open { p.muted } else { p.faint }),
        );
    }
    if open {
        line = line.fill(p.layer1).shadow(1.0, 2.0, p.shadow);
    }
    line.on_press_tx(move |s: &mut Host, tx: &mut Tx| {
        if s.session.as_deref() != Some(id.as_str()) {
            // Opened in its own folder: the agent runs its tools there.
            s.open_session(&id, &cwd);
        }
        tx.instant();
    })
}

fn new_row(s: &Host, p: &Pal) -> El {
    let mut new = row()
        .key("new-session")
        .grow(1.0)
        .h(32.0)
        .px(10.0)
        .gap(9.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .child(icon(&icons::PLUS, 14.0).color(p.muted))
        .child(
            text(words::new_chat().to_owned())
                .font(style(13.0, 400.0))
                .color(p.text)
                .grow(1.0),
        )
        .child(
            text("⌘N".to_owned())
                .font(style(11.0, 400.0))
                .color(p.faint),
        )
        .on_press_tx(|s: &mut Host, tx: &mut Tx| {
            s.new_session();
            tx.focus("composer", false);
            tx.instant();
        });
    if s.on_home() {
        new = new.fill(p.layer1).shadow(1.0, 2.0, p.shadow);
    }
    let add = el()
        .key("add-folder")
        .size(32.0, 32.0)
        .radius(7.0)
        .center()
        .hover(p.hover)
        .label(words::add_folder())
        .child(icon(&icons::FOLDER_PLUS, 15.0).color(p.muted))
        .on_press_tx(|_s: &mut Host, tx: &mut Tx| pick_folder(tx));
    row().w_full().gap(4.0).child(new).child(add)
}

/// Asks for a folder and starts a new chat there.
pub fn pick_folder(tx: &mut Tx) {
    tx.open_folder(
        FileDialogOptions::new(),
        |s: &mut Host, picked, tx: &mut Tx| {
            if let Ok(Some(dir)) = picked {
                s.new_session();
                s.cwd = dir.display().to_string();
                tx.focus("composer", false);
                tx.instant();
            }
        },
    );
}

pub fn view(s: &Host, p: &Pal) -> El {
    let open = s.session.as_deref();
    let list = projects(&s.sessions, &s.cwd, open, chrono::Utc::now(), kept);
    let mut groups = col().key("sessions").w_full().gap(1.0);
    for project in &list {
        let path = project.path.to_owned();
        groups = groups.child(section_label(p, folder_name(project.path), path.clone()));
        if project.rows.is_empty() {
            groups = groups.child(
                text(words::no_chats().to_owned())
                    .font(style(12.0, 400.0))
                    .color(p.faint)
                    .pl(18.0)
                    .py(4.0),
            );
            continue;
        }
        let expanded = s.expanded.contains(project.path);
        let rows = visible(&project.rows, expanded, open);
        for r in &rows {
            groups = groups.child(chat_row(s, p, r));
        }
        let hidden = project.rows.len() - rows.len();
        if hidden > 0 || (expanded && project.rows.len() > SHOWN) {
            let label = if expanded {
                words::show_less().to_owned()
            } else {
                words::show_more(hidden)
            };
            groups = groups.child(
                el().key(format!("more-{path}"))
                    .w_full()
                    .pl(18.0)
                    .py(6.0)
                    .child(text(label).font(style(12.0, 400.0)).color(p.faint))
                    .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                        if !s.expanded.remove(&path) {
                            s.expanded.insert(path.clone());
                        }
                        tx.instant();
                    }),
            );
        }
    }
    let mut column = col()
        .key("sidebar")
        .w(WIDTH)
        .h_full()
        .fill(p.bg_deep)
        .border(1.0, p.border_muted)
        .px(10.0)
        .pt(44.0)
        .pb(10.0)
        .gap(6.0)
        .child(new_row(s, p))
        .child(
            el().key("sessions-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(groups),
        );
    if let Some(status) = &s.status {
        column = column.child(
            text(status.clone())
                .font(style(12.0, 400.0))
                .color(p.faint)
                .px(10.0),
        );
    }
    column
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    fn session(id: &str, cwd: &str, title: Option<&str>) -> serde_json::Value {
        json!({"sessionId": id, "cwd": cwd, "title": title, "updatedAt": "2026-12-06T10:00:00Z"})
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        "2026-12-06T12:00:00Z".parse().unwrap()
    }

    #[test]
    fn a_folder_is_named_by_its_last_part() {
        assert_eq!(super::folder_name("/Users/me/code/app/"), "app");
        assert_eq!(super::folder_name("/"), "/");
    }

    #[test]
    fn chats_are_grouped_by_project_and_a_worktree_joins_its_project() {
        let list = vec![
            session("a", "/p/app", Some("Fix the build")),
            session("b", "/p/app", None),
            session("c", "/p/site", Some("Hero image")),
            session("d", "/p/app/.claude/worktrees/x-1", Some("Try a branch")),
            session("e", "/tmp/run", Some("A tool's run")),
        ];
        let got = super::projects(&list, "/p/app", None, now(), |p| p != "/tmp/run");
        let shape: Vec<_> = got
            .iter()
            .map(|p| (p.path, p.rows.iter().map(|r| r.id).collect::<Vec<_>>()))
            .collect();
        assert_eq!(shape, [("/p/app", vec!["a", "d"]), ("/p/site", vec!["c"])]);
        // A worktree's chat still opens in the worktree.
        assert_eq!(got[0].rows[1].cwd, "/p/app/.claude/worktrees/x-1");
        assert_eq!(got[0].rows[0].age, Some(7200));
    }

    #[test]
    fn the_folder_in_the_window_is_listed_even_before_its_first_chat() {
        let list = vec![session("c", "/p/site", Some("Hero image"))];
        let got = super::projects(&list, "/p/new", None, now(), |_| true);
        assert_eq!(got[0].path, "/p/new");
        assert!(got[0].rows.is_empty());
    }

    #[test]
    fn a_project_folds_all_but_its_newest_and_keeps_the_open_one() {
        let list: Vec<_> = (0..8)
            .map(|i| session(&format!("s{i}"), "/p/app", Some("t")))
            .collect();
        let got = super::projects(&list, "/p/app", Some("s7"), now(), |_| true);
        let rows = &got[0].rows;
        let ids = |v: Vec<&super::Row>| v.iter().map(|r| r.id.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            ids(super::visible(rows, false, Some("s7"))),
            ["s0", "s1", "s2", "s3", "s4", "s7"]
        );
        assert_eq!(super::visible(rows, true, None).len(), 8);
    }
}
