//! Finding a chat by its title: a box over the window, opened from the sidebar or with ⌘K. Empty, it lists the
//! latest chats; typed into, the ones whose title holds the words, archived ones too. The arrow keys move the
//! marked chat, and Enter opens it.

use rune::{El, Key, KeyEvent, TextEdit, TextStyle, Tx, col, el, icon, row, text, text_input};
use session_view::palette::Pal;

use crate::host::Host;
use crate::{icons, words};

const BOX_W: f32 = 560.0;
/// The most chats listed at once.
const SHOWN: usize = 9;

#[derive(Default)]
pub struct State {
    pub open: bool,
    query: TextEdit,
    /// The listed chat Enter opens, counted from the top.
    at: usize,
}

/// A chat the box lists.
struct Hit {
    id: String,
    cwd: String,
    title: String,
    age: Option<i64>,
}

pub fn toggle(s: &mut Host, tx: &mut Tx) {
    if s.search.open {
        close(s, tx);
        return;
    }
    s.search.open = true;
    s.search.query = TextEdit::new("");
    s.search.query.focused = true;
    s.search.at = 0;
    tx.focus("search-input", false);
    tx.instant();
}

fn close(s: &mut Host, tx: &mut Tx) {
    s.search.open = false;
    s.search.query.focused = false;
    tx.instant();
}

/// Whether `title` holds every word of `query`, with case and Turkish letters set aside.
fn matches(title: &str, query: &str) -> bool {
    let title = crate::settings::fold(title);
    crate::settings::fold(query)
        .split_whitespace()
        .all(|w| title.contains(w))
}

/// The chats whose title holds every word of `query`, newest first as codezal lists them.
fn hits(s: &Host, query: &str) -> Vec<Hit> {
    let now = chrono::Utc::now();
    s.sessions
        .iter()
        .filter_map(|v| {
            let id = v["sessionId"].as_str()?;
            let cwd = v["cwd"].as_str()?;
            let title = v["title"]
                .as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty())?;
            if !matches(title, query) {
                return None;
            }
            let age = v["updatedAt"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| (now - t.with_timezone(&chrono::Utc)).num_seconds());
            Some(Hit {
                id: id.to_owned(),
                cwd: cwd.to_owned(),
                title: title.to_owned(),
                age,
            })
        })
        .take(SHOWN)
        .collect()
}

/// The mark moved one row down or up among `len` rows, stopping at either end.
fn step(at: usize, len: usize, down: bool) -> usize {
    if down {
        (at + 1).min(len.saturating_sub(1))
    } else {
        at.saturating_sub(1)
    }
}

/// The arrows move the mark; any other key changes the search, whose first chat is then marked again.
fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let down = match ev.key {
        Key::Down => true,
        Key::Up => false,
        Key::Enter | Key::Escape | Key::Left | Key::Right => return false,
        _ => {
            s.search.at = 0;
            return false;
        }
    };
    let len = hits(s, s.search.query.text.trim()).len();
    s.search.at = step(s.search.at, len, down);
    tx.instant();
    true
}

fn open(s: &mut Host, id: &str, cwd: &str, tx: &mut Tx) {
    close(s, tx);
    if s.session.as_deref() != Some(id) {
        s.open_session(id, cwd);
    }
    tx.focus("prompt", false);
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

pub fn overlay(s: &Host, p: &Pal) -> Vec<El> {
    if !s.search.open {
        return Vec::new();
    }
    let query = s.search.query.text.trim();
    let found = hits(s, query);
    let input = row()
        .w_full()
        .h(48.0)
        .px(16.0)
        .gap(10.0)
        .center_y()
        .child(icon(&icons::SEARCH, 16.0).color(p.faint))
        .child(
            text_input(&s.search.query, style(14.0, 400.0))
                .key("search-input")
                .single_line()
                .label(words::search_chats())
                .placeholder(words::search_chats(), p.faint)
                .color(p.text)
                .on_edit(|s: &mut Host| &mut s.search.query)
                .on_escape(close)
                .on_submit(|s: &mut Host, tx: &mut Tx| {
                    let at = s.search.at;
                    let marked = hits(s, s.search.query.text.trim()).into_iter().nth(at);
                    match marked {
                        Some(h) => open(s, &h.id, &h.cwd, tx),
                        None => close(s, tx),
                    }
                })
                .grow(1.0)
                .min_w(0.0),
        );
    let heading = if query.is_empty() {
        words::recent_chats()
    } else {
        words::matching_chats()
    };
    let mut list = col().w_full().px(8.0).pt(8.0).pb(10.0).gap(1.0).child(
        text(heading.to_owned())
            .font(style(12.0, 400.0))
            .color(p.faint)
            .px(8.0)
            .py(6.0),
    );
    if found.is_empty() {
        list = list.child(
            text(words::no_matching_chat().to_owned())
                .font(style(13.0, 400.0))
                .color(p.faint)
                .px(8.0)
                .py(8.0),
        );
    }
    let at = s.search.at.min(found.len().saturating_sub(1));
    for (i, h) in found.into_iter().enumerate() {
        list = list.child(hit_row(p, h, i == at));
    }
    let panel = col()
        .key("search")
        .w(BOX_W)
        .radius(12.0)
        .fill(p.layer2)
        .border(1.0, p.border)
        .shadow(4.0, 18.0, p.shadow)
        .clip_rounded(12.0)
        .child(input)
        .child(el().w_full().h(1.0).fill(p.border_muted))
        .child(list)
        .on_key_preview(key);
    // A press anywhere else closes it; the box sits a little above the middle, where the eye already is.
    let scrim = el()
        .key("search-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.scrim)
        .on_press_tx(close);
    let place = col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .items_center()
        .pt(96.0)
        .child(panel);
    vec![scrim, place]
}

fn hit_row(p: &Pal, h: Hit, marked: bool) -> El {
    let folder = crate::sidebar::folder_of(&h.cwd).to_owned();
    let (id, cwd) = (h.id.clone(), h.cwd.clone());
    let mut item = row()
        .key(format!("search-{}", h.id))
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(8.0)
        .radius(8.0)
        .center_y()
        .hover(p.hover)
        .child(
            text(h.title)
                .font(style(13.5, 400.0))
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(
            text(folder)
                .font(style(13.0, 400.0))
                .color(p.faint)
                .truncate()
                .min_w(0.0),
        )
        .child(el().grow(1.0))
        .children(
            h.age
                .map(|a| text(words::ago(a)).font(style(12.0, 400.0)).color(p.faint)),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| open(s, &id, &cwd, tx));
    if marked {
        item = item.fill(p.hover);
    }
    item
}

#[cfg(test)]
mod tests {
    use super::{matches, step};

    #[test]
    fn the_mark_stops_at_either_end() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 2);
        assert_eq!(step(0, 3, false), 0);
        assert_eq!(step(2, 3, false), 1);
        assert_eq!(step(0, 0, true), 0);
    }

    #[test]
    fn every_word_must_be_in_the_title() {
        let title = "Sistem genelinde yazı tipi";
        assert!(matches(title, "YAZI sis"));
        assert!(matches(title, ""));
        assert!(!matches(title, "tipi gece"));
    }
}
