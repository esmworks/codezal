//! The sidebar's menus, as the system draws them, and the question asked before something is lost.

use rune::{El, PopupAnchor, PopupItem, PopupMenu, Tx, row};
use rune_kit::{Button, ButtonVariant, Dialog};
use session_view::palette::{Pal, kit};

use super::{Confirm, PINNED};
use crate::host::Host;
use crate::words;

fn item(id: &str, title: &str, symbol: &str) -> PopupItem {
    PopupItem::new(id, title).symbol(symbol)
}

/// A chat's menu, or the picked chats' when it is one of several picked.
pub fn chat(s: &mut Host, id: String, title: String, at: PopupAnchor, tx: &mut Tx) {
    let marks = super::shown_marks(s);
    if marks.len() > 1 && marks.contains(&id) {
        return picked(s, at, tx);
    }
    s.sidebar.marks.clear();
    let saved = &s.sidebar.saved;
    let menu = if saved.is_archived(&id) {
        PopupMenu::new()
            .item(item("unarchive", words::unarchive(), "tray.and.arrow.up"))
            .separator()
            .item(item("delete", words::delete_chat(), "trash"))
    } else {
        let pin = if saved.is_pinned(&id) {
            item("unpin", words::unpin(), "pin.slash")
        } else {
            item("pin", words::pin(), "pin")
        };
        let menu = PopupMenu::new().item(pin);
        // Titles are given by Codezal's agent; another agent names its sessions itself.
        let menu = if s.foreign() {
            menu
        } else {
            menu.item(item("rename", words::rename(), "pencil"))
        };
        menu.item(item("archive", words::archive(), "archivebox"))
            .separator()
            .item(item("delete", words::delete_chat(), "trash"))
    };
    tx.popup_menu(menu, at, move |s: &mut Host, picked, tx: &mut Tx| {
        let ids = [id.clone()];
        match picked {
            Some("pin") => super::set_pinned(s, &ids, true),
            Some("unpin") => super::set_pinned(s, &ids, false),
            Some("archive") => super::set_archived(s, &ids, true),
            Some("unarchive") => super::set_archived(s, &ids, false),
            Some("rename") => super::start_rename(s, &id, &title, tx),
            Some("delete") => s.sidebar.confirm = Some(Confirm::Delete(vec![(id, title)])),
            _ => {}
        }
        tx.instant();
    });
}

/// The menu for every chat picked with ⌘ or ⇧.
fn picked(s: &mut Host, at: PopupAnchor, tx: &mut Tx) {
    let n = s.sidebar.marks.len();
    let menu = PopupMenu::new()
        .item(PopupItem::new("count", words::picked(n)).enabled(false))
        .item(item("pin", words::pin(), "pin"))
        .item(item("archive", words::archive(), "archivebox"))
        .item(item("clear", words::clear_picks(), "xmark"))
        .separator()
        .item(item("delete", &words::delete_chats(n), "trash"));
    tx.popup_menu(menu, at, |s: &mut Host, picked, tx: &mut Tx| {
        let ids = super::shown_marks(s).to_vec();
        match picked {
            Some("pin") => super::set_pinned(s, &ids, true),
            Some("archive") => super::set_archived(s, &ids, true),
            Some("clear") => {}
            Some("delete") => {
                let titled = ids.iter().map(|id| (id.clone(), title_of(s, id))).collect();
                s.sidebar.confirm = Some(Confirm::Delete(titled));
                tx.instant();
                return;
            }
            _ => return,
        }
        s.sidebar.marks.clear();
        tx.instant();
    });
}

fn title_of(s: &Host, id: &str) -> String {
    s.sessions
        .iter()
        .find(|v| v["sessionId"].as_str() == Some(id))
        .and_then(|v| v["title"].as_str())
        .unwrap_or(super::list::UNTITLED)
        .to_owned()
}

/// A project folder's menu: `index` is its place among the `count` listed.
pub fn folder(
    s: &mut Host,
    path: String,
    index: usize,
    count: usize,
    at: PopupAnchor,
    tx: &mut Tx,
) {
    s.sidebar.marks.clear();
    let closed = s.sidebar.saved.is_closed(&path);
    let menu = PopupMenu::new()
        .item(item("new", words::new_chat_here(), "plus"))
        .item(item("up", words::move_up(), "arrow.up").enabled(index > 0))
        .item(item("down", words::move_down(), "arrow.down").enabled(index + 1 < count))
        .item(if closed {
            item("open", words::unfold(), "chevron.down")
        } else {
            item("close", words::fold(), "chevron.right")
        })
        .item(item("terminal", words::open_terminal(), "terminal"))
        .separator()
        .item(item("remove", words::remove_folder(), "minus.circle"));
    tx.popup_menu(menu, at, move |s: &mut Host, picked, tx: &mut Tx| {
        match picked {
            Some("new") => super::new_chat_in(s, &path, tx),
            Some("up") => super::move_group(s, index, index - 1),
            Some("down") => super::move_group(s, index, index + 1),
            Some("open") => super::set_closed(s, &path, false),
            Some("close") => super::set_closed(s, &path, true),
            Some("terminal") => super::terminal_in(s, &path, tx),
            Some("remove") => s.sidebar.confirm = Some(Confirm::RemoveFolder(path)),
            _ => {}
        }
        tx.instant();
    });
}

/// The pinned section's menu: fold it, or unpin everything in it.
pub fn pinned(s: &mut Host, at: PopupAnchor, tx: &mut Tx) {
    let closed = s.sidebar.saved.is_closed(PINNED);
    let menu = PopupMenu::new()
        .item(if closed {
            item("open", words::unfold(), "chevron.down")
        } else {
            item("close", words::fold(), "chevron.right")
        })
        .item(item("unpin", words::unpin_all(), "pin.slash"));
    tx.popup_menu(menu, at, |s: &mut Host, picked, tx: &mut Tx| {
        match picked {
            Some("open") => super::set_closed(s, PINNED, false),
            Some("close") => super::set_closed(s, PINNED, true),
            Some("unpin") => {
                let ids = s.sidebar.saved.pinned.clone();
                super::set_pinned(s, &ids, false);
            }
            _ => {}
        }
        tx.instant();
    });
}

/// The question before chats are deleted or a folder leaves the list, over the whole window.
pub fn overlays(s: &Host, p: &Pal) -> Vec<El> {
    let mut layer = Vec::new();
    let Some(confirm) = &s.sidebar.confirm else {
        return layer;
    };
    let (title, about, act) = match confirm {
        Confirm::Delete(chats) if chats.len() == 1 => (
            words::delete_chat().trim_end_matches('…').to_owned(),
            words::confirm_delete_chat(&chats[0].1),
            words::delete(),
        ),
        Confirm::Delete(chats) => (
            words::delete_chats(chats.len())
                .trim_end_matches('…')
                .to_owned(),
            words::confirm_delete_chats(chats.len()),
            words::delete(),
        ),
        Confirm::RemoveFolder(path) => (
            words::remove_folder().trim_end_matches('…').to_owned(),
            words::confirm_remove_folder(super::folder_name(path)),
            words::remove(),
        ),
    };
    let k = kit(p);
    let buttons = row()
        .key("confirm-buttons")
        .w_full()
        .gap(8.0)
        .padding(16.0)
        .pt(0.0)
        .justify_end()
        .child(
            Button::new(words::cancel())
                .variant(ButtonVariant::Ghost)
                .build(k)
                .key("confirm-cancel")
                .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                    s.sidebar.confirm = None;
                    tx.instant();
                }),
        )
        .child(
            Button::new(act)
                .variant(ButtonVariant::Danger)
                .build(k)
                .key("confirm-yes")
                .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                    match s.sidebar.confirm.take() {
                        Some(Confirm::Delete(chats)) => {
                            let ids: Vec<String> = chats.into_iter().map(|(id, _)| id).collect();
                            super::delete(s, &ids);
                        }
                        Some(Confirm::RemoveFolder(path)) => super::remove_folder(s, &path),
                        None => {}
                    }
                    tx.instant();
                }),
        );
    Dialog::new("confirm", title)
        .open(true)
        .description(about)
        .fit()
        .width(400.0)
        .click_outside(true)
        .on_close(|s: &mut Host| s.sidebar.confirm = None)
        .child(buttons)
        .build(k, &mut layer);
    layer
}
