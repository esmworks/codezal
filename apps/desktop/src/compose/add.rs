//! The composer's `+`: files, a folder or pictures for the message. They wait above its words as when they are
//! dropped on the composer, and a file's or folder's path goes out with the message for the agent to read.

use rune::{FileDialogOptions, PopupAnchor, PopupItem, PopupMenu, Tx};

use crate::host::Host;

/// Opens the `+` menu under the button.
pub fn menu(tx: &mut Tx) {
    let menu = PopupMenu::new()
        .item(PopupItem::new("files", words::files()))
        .item(PopupItem::new("folder", words::folder()))
        .item(PopupItem::new("images", words::images()));
    tx.popup_menu(
        menu,
        PopupAnchor::Key("add".into()),
        |_s: &mut Host, picked, tx: &mut Tx| match picked {
            Some("files") => files(tx),
            Some("folder") => folder(tx),
            Some("images") => crate::attach::pick(tx),
            _ => {}
        },
    );
}

fn files(tx: &mut Tx) {
    let options = FileDialogOptions {
        title: words::files().trim_end_matches('…').into(),
        ..Default::default()
    };
    tx.open_files(options, |s: &mut Host, answer, tx: &mut Tx| match answer {
        Ok(Some(paths)) => {
            crate::attach::paste_files(s, &paths);
            s.edit.focused = true;
            tx.instant();
        }
        Ok(None) => {}
        Err(e) => crate::notify::problem(s, crate::alert::words::cannot_add_file(), &e.to_string()),
    });
}

fn folder(tx: &mut Tx) {
    tx.open_folder(
        FileDialogOptions::new(),
        |s: &mut Host, picked, tx: &mut Tx| match picked {
            Ok(Some(dir)) => {
                crate::attach::paste_files(s, &[dir]);
                s.edit.focused = true;
                tx.instant();
            }
            Ok(None) => {}
            Err(e) => {
                crate::notify::problem(s, crate::alert::words::cannot_add_file(), &e.to_string())
            }
        },
    );
}

mod words {
    use crate::words::pick;

    pub fn files() -> &'static str {
        pick("Dosya…", "Files…")
    }

    pub fn folder() -> &'static str {
        pick("Klasör…", "Folder…")
    }

    pub fn images() -> &'static str {
        pick("Resim…", "Pictures…")
    }
}
