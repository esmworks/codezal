//! Finding a chat: a box over the window, opened from the sidebar or with ⌘K. Empty, it lists the latest chats;
//! typed into, the ones whose title holds the words, archived ones too, and after them the ones where a message
//! holds them, shown with the line it says it in. The arrow keys move the marked chat, and Enter opens it.
//!
//! The messages are read from codezal's saved sessions on a thread each time the box opens, keeping the chats that
//! did not change since; until that read is in, the box finds by title alone.

mod index;

use rune::{El, Key, KeyEvent, TextEdit, TextStyle, Tx, col, el, icon, row, text, text_input};
use session_view::palette::Pal;

use crate::host::Host;
use crate::panel::work::{Pending, arrived};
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
    /// What the chats said, as last read.
    index: index::Index,
    building: Option<Pending<index::Index>>,
    /// The chats listed, and the search they were found for; `None` once a new read came in.
    results: Vec<Hit>,
    found_for: Option<String>,
}

/// A chat the box lists, and the line of it that holds the words when they are not in its title.
struct Hit {
    id: String,
    cwd: String,
    title: String,
    age: Option<i64>,
    said: Option<String>,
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
    s.search.found_for = None;
    read_chats(s);
    refresh(s);
    tx.focus("search-input", false);
    tx.instant();
}

fn close(s: &mut Host, tx: &mut Tx) {
    s.search.open = false;
    s.search.query.focused = false;
    tx.instant();
}

/// Starts reading what the chats said, unless a read is already on its way.
fn read_chats(s: &mut Host) {
    if s.search.building.is_some() {
        return;
    }
    let wanted: Vec<(String, String)> = s
        .sessions
        .iter()
        .filter_map(|v| {
            let id = v["sessionId"].as_str()?;
            let updated = v["updatedAt"].as_str().unwrap_or_default();
            Some((id.to_owned(), updated.to_owned()))
        })
        .collect();
    let old = std::mem::take(&mut s.search.index);
    let wake = s.waker.clone();
    s.search.building = Some(Pending::spawn(wake.as_ref(), move || {
        index::build(wanted, old)
    }));
}

/// Takes in a finished read and finds the chats again when the search changed; whether the box shows anything new.
pub fn tick(s: &mut Host) -> bool {
    if let Some(index) = arrived(&mut s.search.building) {
        s.search.index = index;
        s.search.found_for = None;
    }
    s.search.open && refresh(s)
}

/// Finds the chats for what is typed, unless they were found for it already; whether the list changed.
fn refresh(s: &mut Host) -> bool {
    let query = s.search.query.text.trim().to_owned();
    if s.search.found_for.as_deref() == Some(query.as_str()) {
        return false;
    }
    s.search.results = hits(s, &query);
    s.search.found_for = Some(query);
    true
}

/// Whether `title` holds every word of `query`, with case and Turkish letters set aside.
fn matches(title: &str, query: &str) -> bool {
    let title = crate::settings::fold(title);
    crate::settings::fold(query)
        .split_whitespace()
        .all(|w| title.contains(w))
}

/// The chats whose title holds every word of `query`, then those where a message holds them, each newest first as
/// codezal lists them.
fn hits(s: &Host, query: &str) -> Vec<Hit> {
    let now = chrono::Utc::now();
    let words: Vec<String> = crate::settings::fold(query)
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let chats = s.sessions.iter().filter_map(|v| {
        let id = v["sessionId"].as_str()?;
        let cwd = v["cwd"].as_str()?;
        let title = v["title"]
            .as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())?;
        let age = v["updatedAt"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| (now - t.with_timezone(&chrono::Utc)).num_seconds());
        Some(Hit {
            id: id.to_owned(),
            cwd: cwd.to_owned(),
            title: title.to_owned(),
            age,
            said: None,
        })
    });
    let (mut by_title, rest): (Vec<Hit>, Vec<Hit>) = chats.partition(|h| matches(&h.title, query));
    by_title.truncate(SHOWN);
    if words.is_empty() {
        return by_title;
    }
    let room = SHOWN - by_title.len();
    let by_message = rest.into_iter().filter_map(|mut h| {
        h.said = Some(index::find(s.search.index.get(&h.id)?, &words)?);
        Some(h)
    });
    by_title.extend(by_message.take(room));
    by_title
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
    refresh(s);
    s.search.at = step(s.search.at, s.search.results.len(), down);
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
    let found = &s.search.results;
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
                    refresh(s);
                    let marked = s.search.results.get(s.search.at);
                    match marked.map(|h| (h.id.clone(), h.cwd.clone())) {
                        Some((id, cwd)) => open(s, &id, &cwd, tx),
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
    for (i, h) in found.iter().enumerate() {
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

fn hit_row(p: &Pal, h: &Hit, marked: bool) -> El {
    let folder = crate::sidebar::folder_of(&h.cwd).to_owned();
    let (id, cwd) = (h.id.clone(), h.cwd.clone());
    let top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(h.title.clone())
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
        );
    let mut item = col()
        .key(format!("search-{}", h.id))
        .w_full()
        .h(if h.said.is_some() { 54.0 } else { 36.0 })
        .px(10.0)
        .gap(3.0)
        .radius(8.0)
        .justify_center()
        .hover(p.hover)
        .child(top)
        .children(h.said.as_ref().map(|line| {
            text(line.clone())
                .font(style(12.5, 400.0))
                .color(p.faint)
                .truncate()
                .w_full()
                .min_w(0.0)
        }))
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
