//! Word that a chat needs the person: its turn ended, or it asks for a permission or an answer.
//!
//! While the window is in front, a chat other than the one shown says so in a card in the window's corner, which
//! opens it; the chat shown says nothing, since its timeline already does. While the window is behind another app,
//! the system's notification says it, and a click on it brings the window back on that chat. The system takes
//! notifications only from the bundled app, so a window run straight from its build posts none.
//!
//! Something the person did that failed is said in a card of its own too (see [`problem`]), in front or not.

use std::sync::Mutex;

use rune::{El, TextStyle, Tx, Waker, col, el, icon, row, text};
use session_view::palette::Pal;

use crate::fold::Ended;
use crate::host::Host;
use crate::icons;
use crate::words;

/// How long a card stays, in milliseconds.
const SHOWN_FOR: i64 = 8000;
/// How long a card saying what failed stays: the reason may take longer to read than a chat's news.
const PROBLEM_FOR: i64 = 12000;
/// The most cards at once: the oldest go first.
const MOST: usize = 3;

pub struct Card {
    pub id: u64,
    /// The chat it is news of, which a press opens; `None` for what failed.
    pub session: Option<String>,
    pub title: String,
    pub body: String,
    until: i64,
}

#[derive(Default)]
pub struct State {
    pub cards: Vec<Card>,
    next: u64,
}

/// The chats whose system notification was clicked, which the window opens on its next frame.
static CLICKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Listens for clicks on the system's notifications.
pub fn setup(waker: Waker) {
    if rune::is_headless() || !rune_notify::available() {
        return;
    }
    rune_notify::on_click(move |click| {
        if let Some(session) = click.get("session")
            && let Ok(mut q) = CLICKED.lock()
        {
            q.push(session.to_owned());
            waker();
        }
    });
}

/// What happened to a chat, as the person is told.
pub enum News<'a> {
    Ended(&'a Ended),
    Asks,
}

/// Tells the person about chat `session`, where they would not see it otherwise.
pub fn tell(s: &mut Host, session: &str, news: News) {
    if !s.settings.prefs.notify {
        return;
    }
    let body = match news {
        // A turn the person stopped is no news to them.
        News::Ended(Ended::Stopped) => return,
        News::Ended(Ended::Done) => words::turn_done().to_owned(),
        News::Ended(Ended::Failed(why)) => words::turn_failed(why),
        News::Asks => words::chat_asks().to_owned(),
    };
    let title = crate::sidebar::title(s, session)
        .or_else(|| (s.session.as_deref() == Some(session)).then(|| s.fold.title.clone())?)
        .unwrap_or_else(|| words::a_chat().to_owned());
    if !in_front() {
        post(session, &title, &body);
        return;
    }
    if s.session.as_deref() == Some(session) && !s.on_home() {
        return;
    }
    s.notify
        .cards
        .retain(|c| c.session.as_deref() != Some(session));
    push(s, Some(session.to_owned()), title, body, SHOWN_FOR);
}

/// Says that what the person just did failed (`title`), and why. Neither the setting for news of chats nor the
/// window being behind another app keeps it from being said: it is drawn in the window, where it is about, and it
/// is still there to read when the person comes back to it.
pub fn problem(s: &mut Host, title: &str, why: &str) {
    let (title, body) = (title.to_owned(), why.trim().to_owned());
    // The same failure again, as a click repeated, is one card.
    s.notify
        .cards
        .retain(|c| !(c.session.is_none() && c.title == title && c.body == body));
    push(s, None, title, body, PROBLEM_FOR);
}

fn push(s: &mut Host, session: Option<String>, title: String, body: String, shown_for: i64) {
    let id = s.notify.next;
    s.notify.next += 1;
    s.notify.cards.push(Card {
        id,
        session,
        title,
        body,
        until: s.now_ms + shown_for,
    });
    let over = s.notify.cards.len().saturating_sub(MOST);
    s.notify.cards.drain(..over);
}

/// Whether the person is looking at the window. A headless run counts as looked at, so it draws cards.
fn in_front() -> bool {
    rune::is_headless() || !rune_notify::available() || rune_notify::app_focused()
}

fn post(session: &str, title: &str, body: &str) {
    let n = rune_notify::Notification::new(format!("chat-{session}"), title)
        .body(body)
        .info("session", session);
    rune_notify::post(&n);
}

/// Opens the chats clicked in the system's notifications, and takes away the cards whose time is up; the window
/// wakes for the next one to go, though nothing else happens meanwhile.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    let clicked: Vec<String> = CLICKED
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    let mut changed = false;
    for session in clicked {
        rune_notify::bring_to_front();
        open(s, &session);
        changed = true;
    }
    let (gone, next) = expire(s);
    if let Some(after) = next {
        tx.wake_after(std::time::Duration::from_millis(after));
    }
    changed | gone
}

/// Takes away the cards whose time is up: whether any went, and in how many milliseconds the next one goes.
fn expire(s: &mut Host) -> (bool, Option<u64>) {
    let now = s.now_ms;
    let before = s.notify.cards.len();
    s.notify.cards.retain(|c| c.until > now);
    let next = s.notify.cards.iter().map(|c| c.until).min();
    (
        s.notify.cards.len() != before,
        next.map(|n| (n - now).max(1) as u64),
    )
}

/// The folder chat `session` was started in: as listed, or as the window's own record of it.
fn cwd_of(s: &Host, session: &str) -> Option<String> {
    s.sessions
        .iter()
        .find(|v| v["sessionId"].as_str() == Some(session))
        .and_then(|v| v["cwd"].as_str())
        .map(str::to_owned)
        .or_else(|| s.record.get(session).map(|c| c.cwd.clone()))
}

fn open(s: &mut Host, session: &str) {
    s.notify
        .cards
        .retain(|c| c.session.as_deref() != Some(session));
    if s.session.as_deref() == Some(session) && !s.on_home() {
        return;
    }
    if let Some(cwd) = cwd_of(s, session) {
        s.open_session(session, &cwd);
    }
}

/// The cards, in the window's top right corner under its head bar.
pub fn overlay(s: &Host, p: &Pal) -> Option<El> {
    if s.notify.cards.is_empty() {
        return None;
    }
    let cards = s.notify.cards.iter().rev().map(|c| card(p, c));
    Some(
        el().pin(None, Some(56.0), Some(16.0), None)
            .child(col().key("notify").w(320.0).gap(8.0).children(cards)),
    )
}

fn card(p: &Pal, c: &Card) -> El {
    let id = c.id;
    let close = el()
        .key(format!("notify-close-{id}"))
        .size(22.0, 22.0)
        .center()
        .radius(6.0)
        .hover(p.hover)
        .role("button")
        .label(words::dismiss())
        .child(icon(&icons::X, 12.0).color(p.faint))
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            s.notify.cards.retain(|c| c.id != id);
            tx.instant();
        });
    let failed = c.session.is_none();
    let words_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(c.title.clone())
                .font(TextStyle::new(13.0, 600.0))
                .color(p.text)
                .truncate(),
        )
        .children((!c.body.is_empty()).then(|| {
            text(c.body.clone())
                .font(TextStyle::new(12.0, 400.0))
                .color(p.muted)
                .wrap()
                // A reason is read whole; a chat's news is a line or two of it.
                .max_lines(if failed { 5 } else { 2 })
        }));
    let label = if c.body.is_empty() {
        c.title.clone()
    } else {
        format!("{}: {}", c.title, c.body)
    };
    let card = row()
        .key(format!("notify-{id}"))
        .w_full()
        .px(12.0)
        .py(12.0)
        .gap(10.0)
        .items_start()
        .radius(10.0)
        .fill(p.layer2)
        .border(1.0, p.border)
        .shadow(4.0, 18.0, p.shadow)
        .label(label)
        .children(failed.then(|| icon(&icons::CIRCLE_ALERT, 15.0).color(p.danger).mt(1.0)))
        .child(words_col)
        .child(close);
    match &c.session {
        Some(session) => {
            let session = session.clone();
            card.role("button")
                .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                    open(s, &session);
                    tx.instant();
                })
        }
        None => card.role("alert"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(s: &mut Host, id: &str, title: &str) {
        s.sessions
            .push(serde_json::json!({"sessionId": id, "title": title, "cwd": "/p"}));
    }

    #[test]
    fn a_chat_not_shown_says_its_turn_ended_in_a_card_the_one_shown_says_nothing() {
        let mut s = Host::for_test("/p");
        listed(&mut s, "a", "Fix the build");
        listed(&mut s, "b", "Write docs");
        s.session = Some("b".into());
        tell(&mut s, "b", News::Ended(&Ended::Done));
        assert!(s.notify.cards.is_empty());
        tell(&mut s, "a", News::Ended(&Ended::Done));
        assert_eq!(s.notify.cards.len(), 1);
        assert_eq!(s.notify.cards[0].title, "Fix the build");
        tell(&mut s, "a", News::Ended(&Ended::Stopped));
        assert_eq!(s.notify.cards.len(), 1, "a stop is the person's own doing");
    }

    #[test]
    fn a_card_goes_when_its_time_is_up_and_a_chat_has_one_card() {
        let mut s = Host::for_test("/p");
        listed(&mut s, "a", "A");
        tell(&mut s, "a", News::Ended(&Ended::Done));
        tell(&mut s, "a", News::Asks);
        assert_eq!(s.notify.cards.len(), 1);
        assert_eq!(expire(&mut s), (false, Some(SHOWN_FOR as u64)));
        s.now_ms += SHOWN_FOR + 1;
        assert_eq!(expire(&mut s), (true, None));
        assert!(s.notify.cards.is_empty());
    }

    #[test]
    fn nothing_is_said_when_the_person_turned_it_off() {
        let mut s = Host::for_test("/p");
        s.settings.prefs.notify = false;
        tell(&mut s, "a", News::Ended(&Ended::Done));
        assert!(s.notify.cards.is_empty());
    }

    #[test]
    fn what_failed_is_said_whatever_the_setting_and_once_however_often() {
        let mut s = Host::for_test("/p");
        s.settings.prefs.notify = false;
        problem(&mut s, "Could not go back", "no such message ");
        problem(&mut s, "Could not go back", "no such message");
        assert_eq!(s.notify.cards.len(), 1);
        assert_eq!(s.notify.cards[0].session, None);
        assert_eq!(s.notify.cards[0].body, "no such message");
        assert_eq!(expire(&mut s), (false, Some(PROBLEM_FOR as u64)));
    }
}
