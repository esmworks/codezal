//! The column on the left: a new chat, the pinned chats, the chats kept for each project folder and the archived
//! ones, so going back to one is a single press. Folders and chats each have a menu, from their "···" or a
//! secondary press; ⌘ and ⇧ presses pick several chats at once.

mod list;
mod menus;
pub mod saved;
mod view;

use std::collections::HashSet;
use std::path::PathBuf;

use rune::{FileDialogOptions, TextEdit, Tx};

pub use list::{folder_name, kept};
pub use menus::overlays;
pub use view::view;

use crate::agent::Ask;
use crate::host::Host;
use list::{List, project_of};
use saved::Saved;

/// The column's first width, and the narrowest and widest it can be dragged to.
pub const WIDTH: f32 = 290.0;
const MIN_W: f32 = 220.0;
const MAX_W: f32 = 440.0;

/// Section keys for folding and showing more, apart from any folder's path.
const PINNED: &str = "__pinned";
const ARCHIVE: &str = "__archive";

/// A change that loses something, waiting for the person to say yes.
#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    /// Delete these chats for good: their ids and titles.
    Delete(Vec<(String, String)>),
    /// Take this folder off the list, its chats to the archive.
    RemoveFolder(String),
}

pub struct Sidebar {
    pub saved: Saved,
    path: Option<PathBuf>,
    /// The marks kept here before the agent kept them were offered to it in this run, once.
    handed: bool,
    /// The groups whose whole list of chats shows, not only their newest few.
    pub expanded: HashSet<String>,
    /// The chat being renamed in place, and what is typed.
    pub renaming: Option<String>,
    pub rename_edit: TextEdit,
    pub confirm: Option<Confirm>,
    /// Why the last rename or delete failed, until the next one goes through.
    pub error: Option<String>,
    /// Chats picked with ⌘ or ⇧, and the one a ⇧ press counts from.
    pub marks: Vec<String>,
    pub anchor: Option<String>,
    /// A folder's group being dragged: where it was and where it would land.
    pub drag: Option<(usize, usize)>,
    /// Each group's top and height as last laid out, by folder, for the drag.
    pub boxes: Vec<(String, f32, f32)>,
    /// A drag from the file manager carrying a folder is over the window.
    pub dropping: bool,
    /// The chats whose turn ended while another was shown, lit in the list until they are opened.
    pub unread: HashSet<String>,
}

impl Sidebar {
    pub fn load() -> Sidebar {
        let path = saved::path();
        let saved = Saved::load(path.as_deref());
        Sidebar {
            handed: false,
            saved,
            path,
            expanded: HashSet::new(),
            renaming: None,
            rename_edit: TextEdit::new(""),
            confirm: None,
            error: None,
            marks: Vec::new(),
            anchor: None,
            drag: None,
            boxes: Vec::new(),
            dropping: false,
            unread: HashSet::new(),
        }
    }

    pub fn save(&self) {
        if let Err(e) = self.saved.store(self.path.as_deref()) {
            eprintln!("codezal-desktop: could not keep the sidebar's state: {e}");
        }
    }

    pub fn width(&self) -> f32 {
        self.saved.width.unwrap_or(WIDTH).clamp(MIN_W, MAX_W)
    }

    /// What the column takes of the window: its width, or nothing while it is put away.
    pub fn room(&self) -> f32 {
        if self.saved.hidden { 0.0 } else { self.width() }
    }

    /// Puts the column away, or brings it back, as the next start will find it.
    pub fn toggle(&mut self) {
        self.saved.hidden = !self.saved.hidden;
        self.save();
    }
}

/// The band at the window's top: the window's own buttons, the chat's title, the panel's tabs and the buttons that
/// put the column and the panel away are all centred in it.
pub const BAR_H: f32 = 44.0;
/// Where the window's close button goes, from the window's top left: centred in the band, a little in from the
/// edge.
pub const LIGHTS: (f32, f32) = (16.0, (BAR_H - rune::Chrome::TRAFFIC_LIGHT) / 2.0);
/// Where the button that brings the column back starts from the window's left edge while the column is away: past
/// the window's own buttons on macOS, which draws them inside the window. Windows and Linux keep their own frame
/// above the window's content, so nothing is in the way there.
pub const TOGGLE_LEFT: f32 = if cfg!(target_os = "macos") {
    LIGHTS.0 + 2.0 * rune::Chrome::TRAFFIC_PITCH + rune::Chrome::TRAFFIC_LIGHT + 8.0
} else {
    LIGHTS.0
};
/// The top of a 28 point button centred in the band.
pub const BUTTON_TOP: f32 = (BAR_H - 28.0) / 2.0;

/// The button that puts the column away or brings it back, beside the window's own buttons.
pub fn toggle(p: &session_view::palette::Pal, hidden: bool) -> rune::El {
    use rune::{el, icon};
    el().key("sidebar-toggle")
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover(p.hover)
        .label(crate::words::sidebar_toggle())
        .child(icon(&crate::icons::SIDEBAR, 14.0).color(if hidden { p.muted } else { p.faint }))
        .on_press_tx(|s: &mut Host, tx: &mut Tx| {
            s.sidebar.toggle();
            tx.instant();
        })
}

/// The list as it stands now.
fn layout(s: &Host) -> List<'_> {
    list::build(
        &s.sessions,
        &s.sidebar.saved,
        &s.cwd,
        s.session.as_deref(),
        chrono::Utc::now(),
        kept,
    )
}

/// Chat `session` has news the person did not see come in: its turn ended, or its agent wrote into it, while another
/// chat was shown. A turn they stopped themselves is none.
pub fn unseen(s: &mut Host, session: &str, how: &crate::fold::Ended) {
    if matches!(how, crate::fold::Ended::Stopped) || s.session.as_deref() == Some(session) {
        return;
    }
    s.sidebar.unread.insert(session.to_owned());
}

/// The chat shown has been seen; true when it was lit. Checked on every poll rather than where a chat is opened,
/// since a chat comes to be shown by several ways (opened from the list, back from away, from the background panel,
/// a branch) and one of them missed would leave its dot lit.
pub fn seen(s: &mut Host) -> bool {
    match s.session.as_deref() {
        Some(id) => s.sidebar.unread.remove(id),
        None => false,
    }
}

/// The folders the sidebar lists, in its order: the ones to start a chat in.
pub fn folders(s: &Host) -> Vec<String> {
    layout(s).groups.into_iter().map(|g| g.path).collect()
}

/// The title the chat list shows for a chat, when it has one: what a chat that was opened again goes by
/// until codezal sends a new one.
pub fn title(s: &Host, id: &str) -> Option<String> {
    s.sessions
        .iter()
        .find(|v| v["sessionId"].as_str() == Some(id))
        .and_then(|v| v["title"].as_str())
        .filter(|t| !t.trim().is_empty())
        .map(str::to_owned)
}

/// The name of the project folder a chat in `cwd` is listed under.
pub fn folder_of(cwd: &str) -> &str {
    list::folder_name(list::project_of(cwd))
}

/// How many chats and projects there are to go back to, for the line under the home screen's composer.
pub fn counts(s: &Host) -> (usize, usize) {
    let list = list::build(
        &s.sessions,
        &s.sidebar.saved,
        &s.cwd,
        None,
        chrono::Utc::now(),
        kept,
    );
    let chats = list.pinned.len() + list.groups.iter().map(|g| g.rows.len()).sum::<usize>();
    (
        chats,
        list.groups.iter().filter(|g| !g.rows.is_empty()).count(),
    )
}

/// Asks for a folder, keeps it on the list and starts a new chat there.
pub fn pick_folder(tx: &mut Tx) {
    tx.open_folder(
        FileDialogOptions::new(),
        |s: &mut Host, picked, tx: &mut Tx| {
            if let Ok(Some(dir)) = picked {
                add_folder(s, &dir.display().to_string());
                s.sidebar.save();
                new_chat_in(s, &dir.display().to_string(), tx);
            }
        },
    );
}

/// Whether a drag from the file manager carries a folder to add as a project.
pub fn has_folder(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| p.is_dir())
}

/// Folders dropped on the window become projects, as one picked with ⌘O does; the first opens a new chat. Files
/// among them are left alone.
pub fn dropped(s: &mut Host, paths: &[PathBuf], tx: &mut Tx) {
    s.sidebar.dropping = false;
    let dirs: Vec<String> = paths
        .iter()
        .filter(|p| p.is_dir())
        .map(|p| p.display().to_string())
        .collect();
    let Some(first) = dirs.first().cloned() else {
        tx.instant();
        return;
    };
    // Each lands at the top, so the last added is the first dropped and the list keeps the drag's order.
    for dir in dirs.iter().rev() {
        add_folder(s, dir);
    }
    s.sidebar.save();
    new_chat_in(s, &first, tx);
    tx.instant();
}

fn add_folder(s: &mut Host, dir: &str) {
    s.sidebar.saved.add_folder(dir);
    s.sidebar.saved.set_closed(dir, false);
}

/// The sidebar's side of a new list of chats: take the archive marks the agent lists, hand it the ones kept here
/// before it kept them, and forget pins of chats that are gone.
pub fn listed(s: &mut Host) {
    // A mark handed over is dropped here once the agent lists the chat as archived, read before this window marks
    // anything itself; one the agent did not take is offered again on the next start, not in a loop now.
    let taken: Vec<String> = s
        .sessions
        .iter()
        .filter(|v| is_archived(v))
        .filter_map(|v| v["sessionId"].as_str().map(str::to_owned))
        .collect();
    let before = s.sidebar.saved.handover.len();
    s.sidebar.saved.handover.retain(|id| !taken.contains(id));
    let mut changed = s.sidebar.saved.handover.len() != before;
    if !s.sidebar.handed {
        s.sidebar.handed = true;
        let to_hand: Vec<String> = s
            .sessions
            .iter()
            .filter_map(|v| v["sessionId"].as_str())
            .filter(|id| s.sidebar.saved.handover.iter().any(|h| h == id))
            .map(str::to_owned)
            .collect();
        if !to_hand.is_empty() {
            set_archived(s, &to_hand, true);
        }
    }
    s.sidebar.saved.archived = s
        .sessions
        .iter()
        .filter(|v| is_archived(v))
        .filter_map(|v| v["sessionId"].as_str().map(str::to_owned))
        .collect();
    let ids: Vec<&str> = s
        .sessions
        .iter()
        .filter_map(|v| v["sessionId"].as_str())
        .collect();
    changed |= s.sidebar.saved.prune(&ids);
    if changed {
        s.sidebar.save();
    }
    s.sidebar.marks.retain(|m| ids.contains(&m.as_str()));
}

/// Whether the agent lists this chat as archived.
fn is_archived(v: &serde_json::Value) -> bool {
    v.pointer("/_meta/codezal/archived") == Some(&serde_json::Value::Bool(true))
}

/// Marks a listed chat as the agent will list it once it has archived it or taken it out, so the list shows it
/// at once.
fn mark_archived(v: &mut serde_json::Value, on: bool) {
    // A missing level is made, as writing through an index did.
    let Some(root) = v.as_object_mut() else {
        return;
    };
    let meta = root.entry("_meta").or_insert(serde_json::Value::Null);
    if meta.is_null() {
        *meta = serde_json::json!({});
    }
    let Some(meta) = meta.as_object_mut() else {
        return;
    };
    let codezal = meta.entry("codezal").or_insert(serde_json::Value::Null);
    if codezal.is_null() {
        *codezal = serde_json::json!({});
    }
    if let Some(codezal) = codezal.as_object_mut() {
        codezal.insert("archived".to_owned(), on.into());
    }
}

/// Starts a new chat in a folder.
pub fn new_chat_in(s: &mut Host, path: &str, tx: &mut Tx) {
    s.new_session();
    s.cwd = path.to_owned();
    tx.focus("composer", false);
}

fn set_pinned(s: &mut Host, ids: &[String], on: bool) {
    for id in ids {
        s.sidebar.saved.set_pinned(id, on);
    }
    s.sidebar.save();
}

/// Puts chats in the archive or takes them out, in the agent, which keeps the marks; shown here at once.
fn set_archived(s: &mut Host, ids: &[String], on: bool) {
    let mut recorded = false;
    for id in ids {
        // Putting a chat away is as good as having looked at it.
        if on {
            s.sidebar.unread.remove(id);
        }
        s.sidebar.saved.set_archived(id, on);
        if let Some(v) = s
            .sessions
            .iter_mut()
            .find(|v| v["sessionId"].as_str() == Some(id.as_str()))
        {
            mark_archived(v, on);
        }
        // Another agent keeps no archive: the window's record of the chat keeps the mark.
        if s.record.set_archived(id, on) {
            recorded = true;
        } else if s.pool.agent_of(id).is_none() {
            s.ask(Ask::Archive {
                session: id.clone(),
                archived: on,
            });
        }
    }
    s.sidebar.save();
    if recorded {
        s.keep_record();
    }
}

fn set_closed(s: &mut Host, key: &str, on: bool) {
    s.sidebar.saved.set_closed(key, on);
    s.sidebar.save();
}

/// Starts renaming a chat in place, its title ready to type over.
fn start_rename(s: &mut Host, id: &str, title: &str, tx: &mut Tx) {
    s.sidebar.renaming = Some(id.to_owned());
    s.sidebar.rename_edit = TextEdit::new(title);
    tx.focus("rename", true);
}

/// Gives the chat being renamed what was typed; nothing typed, or the same title, changes nothing.
fn finish_rename(s: &mut Host) {
    let Some(id) = s.sidebar.renaming.take() else {
        return;
    };
    let title = s.sidebar.rename_edit.text.trim().to_owned();
    let Some(v) = s
        .sessions
        .iter_mut()
        .find(|v| v["sessionId"].as_str() == Some(id.as_str()))
    else {
        return;
    };
    if title.is_empty() || v["title"].as_str() == Some(title.as_str()) {
        return;
    }
    let cwd = v["cwd"].as_str().unwrap_or_default().to_owned();
    // Shown at once; the list read after the agent answers confirms it.
    v["title"] = title.clone().into();
    // A chat on another agent is named in the window's own record; that agent names its sessions itself.
    if s.record.rename(&id, &title) {
        s.keep_record();
        return;
    }
    let open = s.session.as_deref() == Some(id.as_str());
    s.ask(Ask::Rename {
        session: id,
        cwd,
        title,
        open,
    });
}

/// Deletes chats for good, after the person said yes. The open one gives way to a new chat first.
fn delete(s: &mut Host, ids: &[String]) {
    if s.session.as_ref().is_some_and(|open| ids.contains(open)) {
        s.new_session();
    }
    let mut recorded = false;
    for id in ids {
        crate::away::stop(s, id);
        // A moved chat's earlier sessions go with it.
        crate::handoff::forget(s, id);
        // A chat on another agent leaves the list; that agent keeps its history, as it keeps its other sessions.
        if s.record.remove(id) {
            recorded = true;
        } else {
            s.ask(Ask::Delete {
                session: id.clone(),
            });
        }
        s.sidebar.saved.set_pinned(id, false);
        s.sidebar.saved.set_archived(id, false);
        s.sidebar.unread.remove(id);
    }
    s.sessions.retain(|v| {
        !v["sessionId"]
            .as_str()
            .is_some_and(|id| ids.iter().any(|d| d == id))
    });
    s.sidebar.marks.clear();
    s.sidebar.save();
    if recorded {
        s.keep_record();
    }
}

/// Takes a folder off the list: its chats go to the archive, where nothing is lost, and it is no longer kept.
fn remove_folder(s: &mut Host, path: &str) {
    let ids: Vec<String> = s
        .sessions
        .iter()
        .filter(|v| v["cwd"].as_str().map(project_of) == Some(path))
        .filter_map(|v| v["sessionId"].as_str().map(str::to_owned))
        .collect();
    set_archived(s, &ids, true);
    s.sidebar.saved.folders.retain(|f| f != path);
    s.sidebar.saved.set_closed(path, false);
    s.sidebar.save();
    // The window's folder is always listed, so while it is this one the group would stay, empty. The open chat,
    // archived with the rest, gives way to a new one, and the window moves to the next folder listed; with none
    // left, it stays where it is.
    if project_of(&s.cwd) == path {
        let next = layout(s)
            .groups
            .iter()
            .map(|g| g.path.clone())
            .find(|p| p != path);
        if let Some(next) = next {
            if s.session.is_some() {
                s.new_session();
            }
            s.cwd = next;
        }
    }
}

/// Moves the group at `from` among those listed to `to`, and keeps that order.
fn move_group(s: &mut Host, from: usize, to: usize) {
    let shown: Vec<String> = layout(s).groups.iter().map(|g| g.path.clone()).collect();
    if from >= shown.len() || from == to {
        return;
    }
    s.sidebar.saved.folders = list::reorder(&shown, &s.sidebar.saved.folders, from, to);
    s.sidebar.save();
}

/// The chats shown, top to bottom, for a ⇧ press to pick the run between two.
fn shown_ids(s: &Host) -> Vec<String> {
    let list = layout(s);
    let open = s.session.as_deref();
    let saved = &s.sidebar.saved;
    let mut ids = Vec::new();
    if !saved.is_closed(PINNED) {
        let expanded = s.sidebar.expanded.contains(PINNED);
        ids.extend(
            list::visible(&list.pinned, expanded, open)
                .iter()
                .map(|r| r.id.to_owned()),
        );
    }
    for g in &list.groups {
        if !saved.is_closed(&g.path) {
            let expanded = s.sidebar.expanded.contains(&g.path);
            ids.extend(
                list::visible(&g.rows, expanded, open)
                    .iter()
                    .map(|r| r.id.to_owned()),
            );
        }
    }
    if saved.archive_open {
        let expanded = s.sidebar.expanded.contains(ARCHIVE);
        ids.extend(
            list::visible(&list.archived, expanded, open)
                .iter()
                .map(|r| r.id.to_owned()),
        );
    }
    ids
}

/// A press on a chat: with ⌘ it is picked or let go, with ⇧ the run from the last one picked (or the open one) is
/// picked; a plain press lets every pick go and opens it.
fn press_chat(s: &mut Host, id: &str, cwd: &str, mods: rune::Mods) {
    if mods.cmd || mods.shift {
        let shown = shown_ids(s);
        let sb = &mut s.sidebar;
        let (marks, anchor) = list::pick(
            &sb.marks,
            sb.anchor.as_deref(),
            s.session.as_deref(),
            &shown,
            id,
            mods.shift,
        );
        sb.marks = marks;
        sb.anchor = anchor;
        return;
    }
    s.sidebar.marks.clear();
    s.sidebar.anchor = Some(id.to_owned());
    if s.session.as_deref() != Some(id) {
        // Opened in its own folder: the agent runs its tools there.
        s.open_session(id, cwd);
    }
}

/// The picks still on screen: a chat folded away or shown no more since it was picked is not acted on.
fn shown_marks(s: &mut Host) -> &[String] {
    let shown = shown_ids(s);
    s.sidebar.marks.retain(|m| shown.contains(m));
    &s.sidebar.marks
}

/// Opens a terminal in the panel, in this folder.
fn terminal_in(s: &mut Host, path: &str, tx: &mut Tx) {
    let wake = s.waker.clone();
    s.panel.open = true;
    s.panel
        .show(crate::panel::Tab::Terminal(0), path, wake.as_ref());
    crate::panel::focus_terminal(s, tx);
}

/// An archived chat as the settings screen lists it.
pub struct Archived {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub age: Option<i64>,
}

/// The archived chats, newest first.
pub fn archived(s: &Host) -> Vec<Archived> {
    layout(s)
        .archived
        .iter()
        .map(|r| Archived {
            id: r.id.to_owned(),
            title: r.title.to_owned(),
            cwd: r.cwd.to_owned(),
            age: r.age,
        })
        .collect()
}

/// Takes a chat back out of the archive, to its project.
pub fn unarchive(s: &mut Host, id: &str) {
    set_archived(s, &[id.to_owned()], false);
}

/// Asks before a chat is deleted for good, with the same question the sidebar asks.
pub fn ask_delete(s: &mut Host, id: String, title: String) {
    s.sidebar.confirm = Some(Confirm::Delete(vec![(id, title)]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fold::Ended;

    #[test]
    fn a_turn_ending_in_a_chat_not_shown_lights_it_but_one_stopped_or_shown_does_not() {
        let mut s = Host::for_test("/p");
        s.session = Some("shown".into());
        unseen(&mut s, "other", &Ended::Done);
        unseen(&mut s, "failed", &Ended::Failed("x".into()));
        unseen(&mut s, "stopped", &Ended::Stopped);
        unseen(&mut s, "shown", &Ended::Done);
        let mut lit: Vec<_> = s.sidebar.unread.iter().cloned().collect();
        lit.sort();
        assert_eq!(lit, ["failed", "other"]);
    }

    #[test]
    fn a_chat_shown_by_any_way_is_seen() {
        let mut s = Host::for_test("/p");
        s.sidebar.unread.insert("a".into());
        // Shown without `open_session`, as coming back from away or the background panel do.
        s.session = Some("a".into());
        assert!(seen(&mut s));
        assert!(s.sidebar.unread.is_empty());
        assert!(!seen(&mut s), "nothing more to clear");
    }

    #[test]
    fn a_chat_deleted_or_archived_is_no_longer_lit() {
        let mut s = Host::for_test("/p");
        s.sidebar
            .unread
            .extend(["gone".to_owned(), "away".to_owned()]);
        delete(&mut s, &["gone".to_owned()]);
        set_archived(&mut s, &["away".to_owned()], true);
        assert!(s.sidebar.unread.is_empty());
    }
}
