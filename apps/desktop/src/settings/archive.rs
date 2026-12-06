//! Archived tasks: every chat put in the archive, to take back out or delete for good. The archive marks are
//! codezal's, so this list and the sidebar's archive section are the same.

use rune::{El, Tx, col, row, text};
use session_view::palette::Pal;

use super::view::{button, note, section, style};
use super::words;
use crate::host::Host;

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let chats = crate::sidebar::archived(s);
    if chats.is_empty() {
        return vec![note(p, words::archive_empty())];
    }
    let rows = chats
        .into_iter()
        .map(|c| {
            let mut about = crate::sidebar::folder_name(&c.cwd).to_owned();
            if let Some(age) = c.age {
                about = format!("{about} · {}", crate::words::ago(age));
            }
            let (restore_id, delete_id, title) = (c.id.clone(), c.id.clone(), c.title.clone());
            row()
                .key(format!("row-archived-{}", c.id))
                .w_full()
                .px(18.0)
                .py(12.0)
                .gap(10.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(c.title.clone())
                                .font(style(14.0, 500.0))
                                .color(p.text)
                                .truncate(),
                        )
                        .child(text(about).font(style(13.0, 400.0)).color(p.faint)),
                )
                .child(
                    button(p, &format!("restore-{}", c.id), words::restore()).on_press_tx(
                        move |s: &mut Host, tx: &mut Tx| {
                            crate::sidebar::unarchive(s, &restore_id);
                            tx.instant();
                        },
                    ),
                )
                .child(
                    button(p, &format!("delete-{}", c.id), words::delete()).on_press_tx(
                        move |s: &mut Host, tx: &mut Tx| {
                            crate::sidebar::ask_delete(s, delete_id.clone(), title.clone());
                            tx.instant();
                        },
                    ),
                )
        })
        .collect();
    vec![section(p, "archived", words::archived_chats(), rows)]
}
