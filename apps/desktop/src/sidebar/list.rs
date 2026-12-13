//! Which chats the sidebar lists and where: the pinned ones on top, then each project folder with its chats, newest
//! first, in the order the person gave the folders, then the archived ones. Kept apart from drawing so the rules
//! can be tested.

use std::path::Path;

use serde_json::Value;

use super::saved::Saved;

/// How many chats a project shows before the rest is asked for: enough for the work in hand, few enough that
/// every project stays in view.
pub const SHOWN: usize = 5;

/// What an open chat is called before its first message names it.
pub const UNTITLED: &str = "…";

/// What separates a path's folders: Windows takes a backslash as well as `/`.
const SEPARATORS: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };

/// The last part of a folder's path, which is how people name their projects.
pub fn folder_name(path: &str) -> &str {
    path.trim_end_matches(SEPARATORS)
        .rsplit(SEPARATORS)
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(path)
}

/// The folders a tool makes a worktree for one task under, as each system spells the path.
#[cfg(not(windows))]
const WORKTREES: &[&str] = &[
    "/.codezal/worktrees/",
    "/.claude/worktrees/",
    "/.worktrees/",
];
#[cfg(windows)]
const WORKTREES: &[&str] = &[
    "/.codezal/worktrees/",
    "\\.codezal\\worktrees\\",
    "/.claude/worktrees/",
    "/.worktrees/",
    "\\.claude\\worktrees\\",
    "\\.worktrees\\",
];

/// The project a folder belongs to: a worktree made for one task counts as the project it was made from.
pub fn project_of(cwd: &str) -> &str {
    for mark in WORKTREES {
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

/// A chat as the list shows it.
#[derive(Debug, PartialEq)]
pub struct Row<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub cwd: &'a str,
    /// Seconds since it last changed.
    pub age: Option<i64>,
}

impl Row<'_> {
    pub fn untitled(&self) -> bool {
        self.title == UNTITLED
    }

    /// It runs in a worktree of its project rather than the project's own folder.
    pub fn in_worktree(&self) -> bool {
        project_of(self.cwd) != self.cwd
    }
}

#[derive(Debug, PartialEq)]
pub struct Group<'a> {
    pub path: String,
    pub rows: Vec<Row<'a>>,
}

#[derive(Debug, Default, PartialEq)]
pub struct List<'a> {
    pub pinned: Vec<Row<'a>>,
    pub groups: Vec<Group<'a>>,
    pub archived: Vec<Row<'a>>,
}

/// Lays out `sessions`, newest first as the agent lists them. A chat that never got a message has no title and
/// nothing in it, so it is left out unless it is the open one. A folder is listed while it has chats or was added
/// by hand, and `current`, the window's folder, always is; one that is gone (`keep` says no) is not.
pub fn build<'a>(
    sessions: &'a [Value],
    saved: &Saved,
    current: &str,
    open: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
    keep: impl Fn(&str) -> bool,
) -> List<'a> {
    // A chat open in a worktree puts the window there; the folder listed is the worktree's project.
    let current = project_of(current);
    let mut list = List::default();
    let mut found: Vec<Group<'a>> = Vec::new();
    for v in sessions {
        let (Some(id), Some(cwd)) = (v["sessionId"].as_str(), v["cwd"].as_str()) else {
            continue;
        };
        let title = v["title"].as_str().filter(|t| !t.trim().is_empty());
        if title.is_none() && open != Some(id) {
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
        if saved.is_archived(id) {
            list.archived.push(row);
            continue;
        }
        if saved.is_pinned(id) {
            list.pinned.push(row);
            continue;
        }
        let path = project_of(cwd);
        if path != current && !keep(path) {
            continue;
        }
        match found.iter_mut().find(|g| g.path == path) {
            Some(g) => g.rows.push(row),
            None => found.push(Group {
                path: path.to_owned(),
                rows: vec![row],
            }),
        }
    }
    // The folders in the order kept for them, then the others by their newest chat.
    for path in &saved.folders {
        match found.iter().position(|g| g.path == *path) {
            Some(i) => list.groups.push(found.remove(i)),
            None if path == current || keep(path) => list.groups.push(Group {
                path: path.clone(),
                rows: Vec::new(),
            }),
            None => {}
        }
    }
    list.groups.append(&mut found);
    if !list.groups.iter().any(|g| g.path == current) {
        list.groups.insert(
            0,
            Group {
                path: current.to_owned(),
                rows: Vec::new(),
            },
        );
    }
    list
}

/// The rows a group shows: its newest few unless opened, and the open chat wherever it falls.
pub fn visible<'a, 'b>(
    rows: &'b [Row<'a>],
    expanded: bool,
    open: Option<&str>,
) -> Vec<&'b Row<'a>> {
    let Some((newest, older)) = rows.split_at_checked(SHOWN).filter(|_| !expanded) else {
        return rows.iter().collect();
    };
    if older.is_empty() {
        return rows.iter().collect();
    }
    let mut shown: Vec<_> = newest.iter().collect();
    if let Some(r) = older.iter().find(|r| Some(r.id) == open) {
        shown.push(r);
    }
    shown
}

/// The folder order to keep after the group at `from` of the `shown` ones moves to `to`. Kept folders not shown
/// (gone for now) stay, after the shown ones, so a move never forgets them.
pub fn reorder(shown: &[String], kept: &[String], from: usize, to: usize) -> Vec<String> {
    let mut order = shown.to_vec();
    if from < order.len() {
        let moved = order.remove(from);
        order.insert(to.min(order.len()), moved);
    }
    for k in kept {
        if !order.contains(k) {
            order.push(k.clone());
        }
    }
    order
}

/// Where a group dragged from `from` lands when the pointer is at `y`: past every other group whose middle is above
/// it. `mids` are the groups' middles, top to bottom, in the same points as `y`.
pub fn landing(mids: &[f32], from: usize, y: f32) -> usize {
    mids.iter()
        .enumerate()
        .filter(|&(i, &m)| i != from && m < y)
        .count()
}

/// The picks after a ⌘ (`range` false) or ⇧ (`range` true) press on chat `id`, and the chat the next ⇧ press counts
/// from. Only chats `shown` take part, so nothing folded away or out of view is ever acted on. ⌘ picks or lets go of
/// one chat, and a first one keeps the open chat picked with it, as a list's selection would; ⇧ picks the run from
/// the last chat picked, or else the open one, to `id`.
pub fn pick(
    marks: &[String],
    anchor: Option<&str>,
    open: Option<&str>,
    shown: &[String],
    id: &str,
    range: bool,
) -> (Vec<String>, Option<String>) {
    let on_screen = |x: &str| shown.iter().any(|s| s == x);
    let mut out: Vec<String> = marks.iter().filter(|m| on_screen(m)).cloned().collect();
    if range {
        let from = anchor
            .filter(|a| on_screen(a))
            .or(open.filter(|o| on_screen(o)))
            .unwrap_or(id);
        let at = |x: &str| shown.iter().position(|s| s == x);
        match (at(from), at(id)) {
            (Some(a), Some(b)) => {
                for x in shown.get(a.min(b)..=a.max(b)).unwrap_or_default() {
                    if !out.contains(x) {
                        out.push(x.clone());
                    }
                }
            }
            _ if !out.iter().any(|m| m == id) => out.push(id.to_owned()),
            _ => {}
        }
        return (out, anchor.map(str::to_owned).or(Some(from.to_owned())));
    }
    if out.iter().any(|m| m == id) {
        out.retain(|m| m != id);
    } else {
        if out.is_empty()
            && let Some(open) = open.filter(|o| *o != id && on_screen(o))
        {
            out.push(open.to_owned());
        }
        out.push(id.to_owned());
    }
    (out, Some(id.to_owned()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::saved::Saved;

    fn session(id: &str, cwd: &str, title: Option<&str>) -> serde_json::Value {
        json!({"sessionId": id, "cwd": cwd, "title": title, "updatedAt": "2026-12-06T10:00:00Z"})
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        "2026-12-06T12:00:00Z".parse().unwrap()
    }

    fn shape(list: &super::List) -> Vec<(String, Vec<String>)> {
        list.groups
            .iter()
            .map(|g| {
                (
                    g.path.clone(),
                    g.rows.iter().map(|r| r.id.to_owned()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn a_folder_is_named_by_its_last_part() {
        assert_eq!(super::folder_name("/Users/me/code/app/"), "app");
        assert_eq!(super::folder_name("/"), "/");
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_folder_is_named_by_its_last_part_and_a_worktree_joins_its_project() {
        assert_eq!(super::folder_name(r"C:\Users\me\code\app\"), "app");
        assert_eq!(
            super::project_of(r"C:\code\app\.claude\worktrees\x-1"),
            r"C:\code\app"
        );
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
        let got = super::build(&list, &Saved::default(), "/p/app", None, now(), |p| {
            p != "/tmp/run"
        });
        assert_eq!(
            shape(&got),
            [
                ("/p/app".into(), vec!["a".into(), "d".into()]),
                ("/p/site".into(), vec!["c".into()])
            ]
        );
        // A worktree's chat still opens in the worktree.
        assert_eq!(got.groups[0].rows[1].cwd, "/p/app/.claude/worktrees/x-1");
        assert!(got.groups[0].rows[1].in_worktree());
        assert_eq!(got.groups[0].rows[0].age, Some(7200));
    }

    #[test]
    fn the_folder_in_the_window_is_listed_even_before_its_first_chat() {
        let list = vec![session("c", "/p/site", Some("Hero image"))];
        let got = super::build(&list, &Saved::default(), "/p/new", None, now(), |_| true);
        assert_eq!(got.groups[0].path, "/p/new");
        assert!(got.groups[0].rows.is_empty());
    }

    #[test]
    fn kept_order_comes_first_added_folders_stay_and_gone_ones_do_not() {
        let list = vec![
            session("a", "/p/app", Some("one")),
            session("c", "/p/site", Some("two")),
            session("d", "/p/new", Some("three")),
        ];
        let saved = Saved {
            folders: vec![
                "/p/site".into(),
                "/p/empty".into(),
                "/p/gone".into(),
                "/p/app".into(),
            ],
            ..Saved::default()
        };
        let got = super::build(&list, &saved, "/p/app", None, now(), |p| p != "/p/gone");
        let paths: Vec<_> = got.groups.iter().map(|g| g.path.as_str()).collect();
        assert_eq!(paths, ["/p/site", "/p/empty", "/p/app", "/p/new"]);
    }

    #[test]
    fn pinned_and_archived_chats_leave_their_project() {
        let list = vec![
            session("a", "/p/app", Some("one")),
            session("b", "/p/app", Some("two")),
            session("c", "/p/gone", Some("three")),
        ];
        let mut saved = Saved::default();
        saved.set_pinned("a", true);
        saved.set_archived("c", true);
        let got = super::build(&list, &saved, "/p/app", None, now(), |p| p != "/p/gone");
        assert_eq!(got.pinned.iter().map(|r| r.id).collect::<Vec<_>>(), ["a"]);
        // An archived chat is listed even when its folder is gone, so it can be found and deleted.
        assert_eq!(got.archived.iter().map(|r| r.id).collect::<Vec<_>>(), ["c"]);
        assert_eq!(shape(&got), [("/p/app".into(), vec!["b".into()])]);
    }

    #[test]
    fn a_project_folds_all_but_its_newest_and_keeps_the_open_one() {
        let list: Vec<_> = (0..8)
            .map(|i| session(&format!("s{i}"), "/p/app", Some("t")))
            .collect();
        let got = super::build(
            &list,
            &Saved::default(),
            "/p/app",
            Some("s7"),
            now(),
            |_| true,
        );
        let rows = &got.groups[0].rows;
        let ids = |v: Vec<&super::Row>| v.iter().map(|r| r.id.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            ids(super::visible(rows, false, Some("s7"))),
            ["s0", "s1", "s2", "s3", "s4", "s7"]
        );
        assert_eq!(super::visible(rows, true, None).len(), 8);
    }

    #[test]
    fn moving_a_group_keeps_the_folders_not_shown() {
        let shown: Vec<String> = ["/a", "/b", "/c"].map(String::from).to_vec();
        let kept: Vec<String> = ["/gone", "/b"].map(String::from).to_vec();
        assert_eq!(
            super::reorder(&shown, &kept, 0, 2),
            ["/b", "/c", "/a", "/gone"]
        );
        assert_eq!(
            super::reorder(&shown, &kept, 2, 0),
            ["/c", "/a", "/b", "/gone"]
        );
    }

    #[test]
    fn a_dragged_group_lands_past_the_middles_above_the_pointer() {
        let mids = [10.0, 50.0, 90.0];
        // Dragged from the top to below the second group's middle.
        assert_eq!(super::landing(&mids, 0, 60.0), 1);
        assert_eq!(super::landing(&mids, 0, 100.0), 2);
        assert_eq!(super::landing(&mids, 2, 0.0), 0);
        assert_eq!(super::landing(&mids, 1, 50.0), 1);
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_first_cmd_press_keeps_the_open_chat_only_when_it_is_shown() {
        let shown = ids(&["a", "b", "c"]);
        let (m, _) = super::pick(&[], None, Some("a"), &shown, "c", false);
        assert_eq!(m, ["a", "c"]);
        // The open chat is folded away: it is not picked with the other.
        let (m, _) = super::pick(&[], None, Some("x"), &shown, "c", false);
        assert_eq!(m, ["c"]);
        // A second ⌘ press on a picked chat lets it go.
        let (m, _) = super::pick(&ids(&["a", "c"]), Some("c"), None, &shown, "c", false);
        assert_eq!(m, ["a"]);
    }

    #[test]
    fn picks_no_longer_shown_are_dropped() {
        let shown = ids(&["b", "c"]);
        let (m, _) = super::pick(&ids(&["a", "b"]), Some("b"), None, &shown, "c", false);
        assert_eq!(m, ["b", "c"]);
    }

    #[test]
    fn a_shift_press_picks_only_the_shown_run() {
        // The archive shows its newest few; the rest are not in `shown`, so a run cannot reach them.
        let shown = ids(&["a", "b", "c", "d"]);
        let (m, anchor) = super::pick(&[], Some("b"), None, &shown, "d", true);
        assert_eq!(m, ["b", "c", "d"]);
        assert_eq!(anchor.as_deref(), Some("b"));
        // With no anchor on screen it counts from the open chat.
        let (m, _) = super::pick(&[], Some("gone"), Some("c"), &shown, "a", true);
        assert_eq!(m, ["a", "b", "c"]);
    }

    #[test]
    fn a_window_in_a_worktree_lists_its_project_not_the_worktree() {
        let list = vec![session(
            "d",
            "/p/app/.claude/worktrees/x-1",
            Some("Try a branch"),
        )];
        let got = super::build(
            &list,
            &Saved::default(),
            "/p/app/.claude/worktrees/x-1",
            Some("d"),
            now(),
            |_| true,
        );
        assert_eq!(shape(&got), [("/p/app".into(), vec!["d".into()])]);
    }
}
