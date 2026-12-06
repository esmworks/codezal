//! The column on the left: the folder the agent works in, a new conversation, and the conversations kept for that
//! folder, newest first, so going back to one is a single press.

use rune::{El, FileDialogOptions, ScrollSpec, TextStyle, Tx, col, el, row, text};
use session_view::dock::{Variant, button};
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::host::Host;

pub const WIDTH: f32 = 264.0;

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

/// The last part of a folder's path, which is how people name their projects.
fn folder_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(path)
}

pub fn view(s: &Host, p: &Pal) -> El {
    let folder = row()
        .key("folder")
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(8.0)
        .radius(10.0)
        .center_y()
        .hover(p.layer2)
        .child(
            text(folder_name(&s.cwd).to_owned())
                .font(style(14.0, 600.0))
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .on_press_tx(|_s: &mut Host, tx: &mut Tx| {
            tx.open_folder(
                FileDialogOptions::new(),
                |s: &mut Host, picked, tx: &mut Tx| {
                    if let Ok(Some(dir)) = picked {
                        s.new_session();
                        s.cwd = dir.display().to_string();
                        tx.instant();
                    }
                },
            );
        });
    let new = button(
        p,
        "new-session",
        "New conversation",
        Variant::Neutral,
        None,
        true,
    )
    .on_press_tx(|s: &mut Host, tx: &mut Tx| {
        s.new_session();
        s.ask(Ask::List);
        tx.focus("composer", false);
        tx.instant();
    });
    let mut list = col().key("sessions").w_full().gap(2.0);
    let here: Vec<_> = s
        .sessions
        .iter()
        .filter(|v| v["cwd"].as_str() == Some(s.cwd.as_str()))
        .collect();
    if here.is_empty() {
        list = list.child(
            text("No conversations in this folder yet.".to_owned())
                .font(style(13.0, 400.0))
                .color(p.faint)
                .px(10.0)
                .pt(8.0),
        );
    }
    for v in here {
        let Some(id) = v["sessionId"].as_str().map(str::to_owned) else {
            continue;
        };
        let title = v["title"]
            .as_str()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or("Untitled")
            .to_owned();
        let open = s.session.as_deref() == Some(id.as_str());
        let cwd = s.cwd.clone();
        list = list.child(
            el().key(format!("session-{id}"))
                .w_full()
                .h(32.0)
                .px(10.0)
                .radius(8.0)
                .center_y()
                .fill(if open {
                    p.layer3
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover(p.layer2)
                .child(
                    text(title)
                        .font(style(13.0, if open { 600.0 } else { 400.0 }))
                        .color(if open { p.text } else { p.muted })
                        .truncate(),
                )
                .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                    if s.session.as_deref() != Some(id.as_str()) {
                        s.open_session(&id, &cwd);
                    }
                    tx.instant();
                }),
        );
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
        .gap(8.0)
        .child(folder)
        .child(new)
        .child(
            el().key("sessions-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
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
    #[test]
    fn a_folder_is_named_by_its_last_part() {
        assert_eq!(super::folder_name("/Users/me/code/app/"), "app");
        assert_eq!(super::folder_name("/"), "/");
    }
}
