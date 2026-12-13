//! Keyboard shortcuts: the keys the window answers to, listed as they are. They cannot be changed yet, so the page
//! shows them rather than offering a recorder that would do nothing.

use rune::{El, row, text};
use session_view::palette::Pal;

use super::view::{line, note, section, style};
use super::words;

/// A key combination drawn as separate key caps.
fn keys(p: &Pal, combo: &[&str]) -> El {
    row().gap(4.0).children(combo.iter().map(|k| {
        row()
            .h(24.0)
            .min_w(24.0)
            .px(7.0)
            .radius(6.0)
            .center()
            .fill(p.layer2)
            .border(1.0, p.border)
            .child(
                text((*k).to_owned())
                    .font(style(12.0, 500.0))
                    .color(p.muted),
            )
    }))
}

fn shortcut(p: &Pal, key: &str, label: &str, combo: &[&str]) -> El {
    line(p, key, label, None, keys(p, combo))
}

pub fn view(p: &Pal) -> Vec<El> {
    let window = vec![
        shortcut(p, "new-chat", words::new_chat(), &["⌘", "N"]),
        shortcut(p, "add-project", words::add_project(), &["⌘", "O"]),
        shortcut(p, "search", words::search_chats(), &["⌘", "K"]),
        shortcut(p, "sidebar", words::sidebar(), &["⌘", "B"]),
        shortcut(p, "settings", words::open_settings(), &["⌘", ","]),
        shortcut(p, "panel", words::side_panel(), &["⌘", "G"]),
        shortcut(p, "changes", words::show_changes(), &["⇧", "⌘", "G"]),
        shortcut(p, "terminal", words::terminal(), &["⌘", "J"]),
    ];
    let chat = vec![
        shortcut(p, "find", words::find_in_chat(), &["⌘", "F"]),
        shortcut(p, "send", words::send(), &["⏎"]),
        shortcut(p, "newline", words::newline(), &["⇧", "⏎"]),
    ];
    vec![
        section(p, "window", words::shortcuts_window(), window),
        section(p, "chat", words::shortcuts_chat(), chat),
        note(p, words::shortcuts_fixed()),
    ]
}
