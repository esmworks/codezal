//! Drawing the sidebar: the new-chat row, then the pinned chats, each project folder's chats and the archive, each
//! under a label that folds it. A label's "+" and "···" and a chat's "···" show under the pointer.

use rune::{El, PopupAnchor, ScrollSpec, TextStyle, Tx, col, el, icon, row, text, text_input};
use session_view::palette::Pal;

use super::list::{self, Row};
use super::{PINNED, menus};
use crate::host::Host;
use crate::{icons, words};

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

/// A small square button that shows only while the pointer is over its row.
fn hover_button(p: &Pal, key: String, glyph: &'static rune::Icon, label: &str) -> El {
    el().key(key)
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .hover(p.layer2)
        .label(label)
        .group_opacity(0.0, 1.0)
        .child(icon(glyph, 13.0).color(p.muted))
}

/// A section's label: its name, and a chevron that says whether it is folded, showing while folded or under the
/// pointer.
fn label_row(p: &Pal, key: String, name: String, closed: bool) -> El {
    let chevron = icon(
        if closed {
            &icons::CHEVRON_RIGHT
        } else {
            &icons::CHEVRON_DOWN
        },
        11.0,
    )
    .color(p.faint);
    row()
        .key(key)
        .w_full()
        .h(26.0)
        .pl(10.0)
        .pr(4.0)
        .gap(4.0)
        .radius(7.0)
        .center_y()
        .hover_group()
        .child(
            text(name)
                .font(style(12.5, 500.0))
                .color(p.faint)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(if closed {
            chevron
        } else {
            chevron.group_opacity(0.0, 1.0)
        })
        .child(el().grow(1.0))
}

fn chat_row(s: &Host, p: &Pal, r: &Row, archived: bool) -> El {
    let open = s.session.as_deref() == Some(r.id);
    let marked = s.sidebar.marks.iter().any(|m| m == r.id);
    let (id, cwd) = (r.id.to_owned(), r.cwd.to_owned());
    // The agent names a new chat after the list was read; the open one takes the name as it arrives.
    let title = match s.fold.title.clone() {
        Some(t) if open && r.untitled() => t,
        _ => r.title.to_owned(),
    };
    let key = format!("session-{id}");
    if s.sidebar.renaming.as_deref() == Some(r.id) {
        return row()
            .key(key)
            .w_full()
            .h(30.0)
            .pl(12.0)
            .pr(8.0)
            .radius(7.0)
            .center_y()
            .fill(p.layer1)
            .border(1.0, p.border)
            .child(
                text_input(&s.sidebar.rename_edit, rune::tok::type_::BODY)
                    .key("rename")
                    .label(words::rename())
                    .color(p.text)
                    .on_edit(|s: &mut Host| &mut s.sidebar.rename_edit)
                    .on_submit(|s: &mut Host, tx: &mut Tx| {
                        super::finish_rename(s);
                        tx.instant();
                    })
                    .on_escape(|s: &mut Host, tx: &mut Tx| {
                        s.sidebar.renaming = None;
                        tx.instant();
                    })
                    .on_focus_change(|s: &mut Host, focused: bool, tx: &mut Tx| {
                        if !focused && s.sidebar.renaming.is_some() {
                            super::finish_rename(s);
                            tx.instant();
                        }
                    })
                    .w_full(),
            );
    }
    let mut line = row()
        .key(key.clone())
        .w_full()
        .h(30.0)
        .pl(12.0)
        .pr(6.0)
        .gap(6.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .hover_group();
    // The chat's dot, in the text's colour: it pulses while the chat's turn runs, shown or not, and stays lit after
    // a turn ended unseen, until the chat is opened.
    let dot = el().size(6.0, 6.0).radius(3.0);
    line = line.child(if (open && s.live) || crate::away::running(s, r.id) {
        dot.fill(p.text)
            .looping(rune::LoopSpec::opacity(2.0, 0.0, 0.35, 1.0))
    } else if !open && s.sidebar.unread.contains(r.id) {
        dot.fill(p.text)
    } else {
        dot
    });
    line = line.child(
        text(title.clone())
            .font(style(13.0, 400.0))
            .color(if archived { p.muted } else { p.text })
            .truncate()
            .grow(1.0)
            .shrink()
            .min_w(0.0),
    );
    if r.in_worktree() {
        line = line.child(
            icon(&icons::BRANCH, 11.0)
                .color(p.faint)
                .label(list::folder_name(r.cwd)),
        );
    }
    // The time gives way to the menu's button under the pointer.
    let mut end = el().h(20.0).min_w(20.0).center();
    if let Some(age) = r.age {
        end = end.child(
            text(words::ago(age))
                .font(style(11.0, 400.0))
                .color(if open || marked { p.muted } else { p.faint })
                .group_opacity(1.0, 0.0),
        );
    }
    let more_key = format!("more-{id}");
    let (mid, mtitle) = (id.clone(), title.clone());
    end = end.child(
        hover_button(p, more_key.clone(), &icons::ELLIPSIS, words::more())
            .pin(Some(0.0), None, Some(0.0), None)
            .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                menus::chat(
                    s,
                    mid.clone(),
                    mtitle.clone(),
                    PopupAnchor::Key(more_key.clone()),
                    tx,
                );
            }),
    );
    line = line.child(end);
    if open || marked {
        line = line.fill(p.layer1).shadow(1.0, 2.0, p.shadow);
    }
    let (sid, stitle) = (id.clone(), title);
    line.on_press_tx(move |s: &mut Host, tx: &mut Tx| {
        let mods = tx.mods();
        super::press_chat(s, &id, &cwd, mods);
        tx.instant();
    })
    .on_secondary_press(move |s: &mut Host, at, tx: &mut Tx| {
        menus::chat(s, sid.clone(), stitle.clone(), at.into(), tx);
    })
}

/// The rows of a section, folded to its newest few, and the line that shows the rest.
fn rows(s: &Host, p: &Pal, out: &mut Vec<El>, key: &str, rows: &[Row], archived: bool) {
    let open = s.session.as_deref();
    let expanded = s.sidebar.expanded.contains(key);
    let shown = list::visible(rows, expanded, open);
    for r in &shown {
        out.push(chat_row(s, p, r, archived));
    }
    let hidden = rows.len() - shown.len();
    if hidden > 0 || (expanded && rows.len() > list::SHOWN) {
        let label = if expanded {
            words::show_less().to_owned()
        } else {
            words::show_more(hidden)
        };
        let key = key.to_owned();
        out.push(
            el().key(format!("show-{key}"))
                .w_full()
                .pl(24.0)
                .py(6.0)
                .child(text(label).font(style(12.0, 400.0)).color(p.faint))
                .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                    if !s.sidebar.expanded.remove(&key) {
                        s.sidebar.expanded.insert(key.clone());
                    }
                    tx.instant();
                }),
        );
    }
}

/// A project folder's label: it folds the group, drags it to a new place, and has "+" and "···" under the pointer.
fn folder_label(s: &Host, p: &Pal, path: &str, index: usize, count: usize) -> El {
    let closed = s.sidebar.saved.is_closed(path);
    let new_path = path.to_owned();
    let menu_path = path.to_owned();
    let menu_key = format!("folder-more-{path}");
    let anchor = menu_key.clone();
    let secondary_path = path.to_owned();
    let toggle_path = path.to_owned();
    label_row(
        p,
        format!("project-{path}"),
        list::folder_name(path).to_owned(),
        closed,
    )
    .child(
        hover_button(
            p,
            format!("folder-new-{path}"),
            &icons::PLUS,
            words::new_chat_here(),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            super::new_chat_in(s, &new_path, tx);
            tx.instant();
        }),
    )
    .child(
        hover_button(p, menu_key, &icons::ELLIPSIS, words::more()).on_press_tx(
            move |s: &mut Host, tx: &mut Tx| {
                menus::folder(
                    s,
                    menu_path.clone(),
                    index,
                    count,
                    PopupAnchor::Key(anchor.clone()),
                    tx,
                );
            },
        ),
    )
    .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
        let closed = s.sidebar.saved.is_closed(&toggle_path);
        super::set_closed(s, &toggle_path, !closed);
        tx.instant();
    })
    .on_secondary_press(move |s: &mut Host, at, tx: &mut Tx| {
        menus::folder(s, secondary_path.clone(), index, count, at.into(), tx);
    })
    .on_drag(move |s: &mut Host, d: &mut rune::Drag, tx: &mut Tx| drag(s, index, count, d, tx))
}

/// Dragging a folder's label carries its group to a new place among the others; it lands where the line shows.
fn drag(s: &mut Host, from: usize, count: usize, d: &mut rune::Drag, tx: &mut Tx) {
    let sb = &mut s.sidebar;
    // Groups laid out before the list got shorter are no longer there.
    sb.boxes.truncate(count);
    let Some(top) = sb.boxes.get(from).map(|b| b.1) else {
        return;
    };
    match d.phase {
        rune::Phase::Down => {}
        rune::Phase::Move => {
            // Only a real move starts a drag, so a press still folds the group.
            if sb.drag.is_none() && d.dy.abs() < 4.0 {
                return;
            }
            let mids: Vec<f32> = sb.boxes.iter().map(|b| b.1 + b.2 / 2.0).collect();
            let to = list::landing(&mids, from, top + d.start_y + d.dy);
            sb.drag = Some((from, to));
        }
        rune::Phase::Up => {
            if let Some((from, to)) = sb.drag.take()
                && !d.cancelled()
            {
                super::move_group(s, from, to);
            }
        }
    }
    tx.instant();
}

/// The thin line where a dragged group would land.
fn landing_line(p: &Pal) -> El {
    el().key("drop-line")
        .w_full()
        .h(2.0)
        .mx(6.0)
        .radius(1.0)
        .fill(p.accent)
}

/// A row at the top of the sidebar: an action with its icon and, when it has one, its shortcut.
fn action_row(
    p: &Pal,
    key: &str,
    glyph: &'static rune::Icon,
    label: &str,
    keys: Option<&str>,
) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(9.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .child(icon(glyph, 14.0).color(p.muted))
        .child(
            text(label.to_owned())
                .font(style(13.0, 400.0))
                .color(p.text)
                .grow(1.0),
        )
        .children(keys.map(|k| text(k.to_owned()).font(style(11.0, 400.0)).color(p.faint)))
}

fn new_row(s: &Host, p: &Pal) -> El {
    let mut new = action_row(
        p,
        "new-session",
        &icons::PLUS,
        words::new_chat(),
        Some("⌘N"),
    )
    .on_press_tx(|s: &mut Host, tx: &mut Tx| {
        s.new_session();
        tx.focus("composer", false);
        tx.instant();
    });
    if s.on_home() {
        new = new.fill(p.layer1).shadow(1.0, 2.0, p.shadow);
    }
    let add = action_row(
        p,
        "add-folder",
        &icons::FOLDER_PLUS,
        words::add_project(),
        Some("⌘O"),
    )
    .on_press_tx(|_s: &mut Host, tx: &mut Tx| super::pick_folder(tx));
    let search = action_row(
        p,
        "search-chats",
        &icons::SEARCH,
        words::search(),
        Some("⌘K"),
    )
    .on_press_tx(crate::search::toggle);
    col().w_full().gap(2.0).child(new).child(add).child(search)
}

/// The column's right edge, dragged to widen or narrow it; a double press gives it its first width back.
fn edge() -> El {
    el().key("sidebar-edge")
        .pin(None, Some(0.0), Some(0.0), Some(0.0))
        .w(6.0)
        .cursor(rune::Cursor::ResizeColumn)
        .on_drag(|s: &mut Host, d: &mut rune::Drag, tx: &mut Tx| {
            tx.instant();
            let sb = &mut s.sidebar;
            match d.phase {
                rune::Phase::Down => d.data = sb.width(),
                rune::Phase::Move => sb.saved.width = Some((d.data + d.dx).round()),
                rune::Phase::Up if d.cancelled() => sb.saved.width = Some(d.data),
                rune::Phase::Up => {
                    sb.saved.width = Some(sb.width());
                    sb.save();
                }
            }
        })
        .on_double_press_tx(|s: &mut Host, tx: &mut Tx| {
            s.sidebar.saved.width = None;
            s.sidebar.save();
            tx.instant();
        })
}

pub fn view(s: &Host, p: &Pal) -> El {
    let list = super::layout(s);
    let saved = &s.sidebar.saved;
    let mut items: Vec<El> = Vec::new();
    if !list.pinned.is_empty() {
        let closed = saved.is_closed(PINNED);
        items.push(
            label_row(
                p,
                "section-pinned".into(),
                words::pinned().to_owned(),
                closed,
            )
            .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                let closed = s.sidebar.saved.is_closed(PINNED);
                super::set_closed(s, PINNED, !closed);
                tx.instant();
            })
            .on_secondary_press(|s: &mut Host, at, tx: &mut Tx| menus::pinned(s, at.into(), tx)),
        );
        if !closed {
            rows(s, p, &mut items, PINNED, &list.pinned, false);
        }
    }
    let count = list.groups.len();
    let drag = s.sidebar.drag.filter(|(from, to)| from != to);
    for (i, g) in list.groups.iter().enumerate() {
        // The group's place were the dragged one taken out, to match where it would land.
        let place = match drag {
            Some((from, _)) if i > from => i - 1,
            _ => i,
        };
        if let Some((from, to)) = drag
            && i != from
            && place == to
        {
            items.push(landing_line(p));
        }
        let mut group = col().key(format!("group-{}", g.path)).w_full().gap(1.0).pt(
            if i == 0 && list.pinned.is_empty() {
                0.0
            } else {
                10.0
            },
        );
        if drag.is_some_and(|(from, _)| from == i) {
            group = group.opacity(0.4);
        }
        group = group.child(folder_label(s, p, &g.path, i, count));
        if !saved.is_closed(&g.path) {
            let mut inner = Vec::new();
            if g.rows.is_empty() {
                inner.push(
                    text(words::no_chats().to_owned())
                        .font(style(12.0, 400.0))
                        .color(p.faint)
                        .pl(24.0)
                        .py(4.0),
                );
            } else {
                rows(s, p, &mut inner, &g.path, &g.rows, false);
            }
            group = group.children(inner);
        }
        let path = g.path.clone();
        items.push(group.on_layout(move |s: &mut Host, r: [f32; 4]| {
            let boxes = &mut s.sidebar.boxes;
            if boxes.len() <= i {
                boxes.resize(i + 1, (String::new(), 0.0, 0.0));
            }
            if let Some(b) = boxes.get_mut(i) {
                *b = (path.clone(), r[1], r[3]);
            }
        }));
    }
    if let Some((_, to)) = drag
        && to + 1 == count
    {
        items.push(landing_line(p));
    }
    if !list.archived.is_empty() {
        let open = saved.archive_open;
        items.push(
            label_row(
                p,
                "section-archive".into(),
                words::archived(list.archived.len()),
                !open,
            )
            .mt(10.0)
            .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                s.sidebar.saved.archive_open = !s.sidebar.saved.archive_open;
                s.sidebar.save();
                tx.instant();
            }),
        );
        if open {
            rows(s, p, &mut items, super::ARCHIVE, &list.archived, true);
        }
    }
    let mut column = col()
        .key("sidebar")
        .w(s.sidebar.width())
        .h_full()
        .fill(p.bg_deep)
        .border(1.0, p.border_muted)
        .px(10.0)
        .pt(super::BAR_H)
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
                // The viewport lays its content out as a row, which would stretch the list to its own height
                // and leave nothing to scroll; the list keeps its own height instead.
                .child(
                    col()
                        .key("sessions")
                        .w_full()
                        .self_start()
                        .gap(1.0)
                        .children(items),
                )
                // A press on the list's empty space lets every pick go.
                .on_background_press_tx(|s: &mut Host, tx: &mut Tx| {
                    if !s.sidebar.marks.is_empty() {
                        s.sidebar.marks.clear();
                        tx.instant();
                    }
                }),
        );
    if let Some(e) = &s.sidebar.error {
        column = column.child(
            text(e.clone())
                .font(style(12.0, 400.0))
                .color(p.danger)
                .px(10.0),
        );
    }
    if let Some(status) = &s.status {
        column = column.child(
            // Why the agent stopped or what it asks for may take more than a line, such as how to sign in.
            text(status.clone())
                .font(style(12.0, 400.0))
                .color(p.faint)
                .wrap()
                .w_full()
                .px(10.0),
        );
    }
    column
        .children(crate::update::card(s, p))
        .children(crate::settings::usage::card(s, p))
        .child(settings_row(p))
        // At the column's top right, level with the window's own buttons.
        .child(
            el().pin(None, Some(super::BUTTON_TOP), Some(10.0), None)
                .child(super::toggle(p, false)),
        )
        .child(edge())
}

/// The way into the settings, at the foot of the column.
fn settings_row(p: &Pal) -> El {
    row()
        .key("open-settings")
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(9.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .child(icon(&icons::SETTINGS, 15.0).color(p.muted))
        .child(
            text(crate::settings::words::settings().to_owned())
                .font(style(13.0, 400.0))
                .color(p.text)
                .grow(1.0),
        )
        .child(
            text("⌘,".to_owned())
                .font(style(11.0, 400.0))
                .color(p.faint),
        )
        .on_press_tx(|s: &mut Host, tx: &mut Tx| crate::settings::open(s, tx))
}
