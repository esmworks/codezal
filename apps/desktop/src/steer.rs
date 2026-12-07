//! Messages sent while the chat's turn runs. An agent that takes steering gets one in that turn: it shows at once
//! and goes out as `_session/steering`. An agent that takes none, or a message the turn could not take, is held:
//! a turn that ends well sends what is held as the next message, one stopped or failed gives it back to the
//! composer, as the terminal UI does.

use std::collections::HashMap;

use opencode_kit::model::Attachment;
use rune::{El, el, text};
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::fold::Ended;
use crate::host::Host;
use crate::words;

/// A message waiting for its chat's turn to end.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Held {
    pub text: String,
    pub images: Vec<Attachment>,
}

#[derive(Default)]
pub struct State {
    /// What each chat holds until its turn ends, in the order sent.
    held: HashMap<String, Vec<Held>>,
    /// What a turn that failed or stopped while its chat was away gave back, for the composer when it opens again.
    back: HashMap<String, Held>,
}

/// Sends `text` (with the pictures going out) into the open chat's running turn, or holds it for its end.
pub fn send(s: &mut Host, text: String) {
    let Some(session) = s.session.clone() else {
        return;
    };
    let images = crate::attach::sending(s);
    if s.peer().is_some_and(|p| p.steering) {
        let now = s.now_ms;
        let shown = s.fold.borrow_mut().user_with(&text, &images, now);
        s.ask(Ask::Steer {
            session,
            text,
            images,
            shown,
        });
    } else {
        hold(s, &session, Held { text, images });
    }
}

fn hold(s: &mut Host, session: &str, h: Held) {
    s.steer.held.entry(session.to_owned()).or_default().push(h);
}

/// How many messages chat `session` holds for the end of its turn.
pub fn held(s: &Host, session: &str) -> usize {
    s.steer.held.get(session).map_or(0, Vec::len)
}

/// The agent's answer to a message sent into a turn. One it refused is taken off the timeline; it is held while
/// the turn still runs, and given back to the composer when the turn is already over.
pub fn answered(s: &mut Host, session: &str, h: Held, shown: &str, result: Result<(), String>) {
    let Err(why) = result else {
        return;
    };
    let current = s.session.as_deref() == Some(session);
    if current {
        s.fold.borrow_mut().unsay(shown);
    } else {
        crate::away::unsay(s, session, shown);
    }
    if (current && s.live) || crate::away::running(s, session) {
        hold(s, session, h);
        if current {
            s.choices.error = Some(words::steer_held(&why));
        }
    } else if current {
        give_back(s, h);
        s.choices.error = Some(words::steer_returned(&why));
    } else {
        s.steer.back.insert(session.to_owned(), h);
    }
}

/// What chat `session` held, as its turn ends `how`: the next message to send when the turn ended well. Otherwise
/// it goes back to the composer (`current`), or waits for the chat to be opened again.
pub fn after(s: &mut Host, session: &str, how: &Ended, current: bool) -> Option<Held> {
    let joined = join(s.steer.held.remove(session)?)?;
    if *how == Ended::Done {
        return Some(joined);
    }
    if current {
        give_back(s, joined);
    } else {
        s.steer.back.insert(session.to_owned(), joined);
    }
    None
}

/// Puts back what a turn of chat `session` gave back while it was away, as the chat opens again.
pub fn restore(s: &mut Host, session: &str) {
    if let Some(h) = s.steer.back.remove(session) {
        give_back(s, h);
    }
}

/// Forgets what a deleted chat held.
pub fn forget(s: &mut Host, session: &str) {
    s.steer.held.remove(session);
    s.steer.back.remove(session);
}

fn join(list: Vec<Held>) -> Option<Held> {
    if list.is_empty() {
        return None;
    }
    let text = list
        .iter()
        .map(|h| h.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let images = list.into_iter().flat_map(|h| h.images).collect();
    Some(Held { text, images })
}

/// A message back in the composer, before what is typed there now.
fn give_back(s: &mut Host, h: Held) {
    let typed = s.edit.text.trim().to_owned();
    let text = if typed.is_empty() {
        h.text
    } else {
        format!("{}\n\n{typed}", h.text)
    };
    s.edit = rune::TextEdit::new(&text);
    s.edit.focused = true;
    for a in h.images {
        session_view::composer::attachments::push_unique(&mut s.attach.files, a);
    }
}

/// The line under the composer while the open chat holds messages.
pub fn waiting(s: &Host, p: &Pal) -> Option<El> {
    let n = held(s, s.session.as_deref()?);
    (n > 0).then(|| {
        el().key("composer-held").px(14.0).pb(8.0).child(
            text(words::held_messages(n))
                .font(crate::settings::view::style(12.0, 400.0))
                .color(p.muted)
                .wrap()
                .w_full(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    use crate::fold::Fold;

    fn chat(live: bool) -> Host {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.fold = RefCell::new(Fold::new("a"));
        s.live = live;
        s
    }

    fn said(s: &Host) -> String {
        format!("{:?}", s.fold.borrow().transcript.messages)
    }

    #[test]
    fn an_agent_without_steering_gets_the_message_when_the_turn_ends_well() {
        let mut s = chat(true);
        send(&mut s, "one".into());
        send(&mut s, "two".into());
        assert_eq!(held(&s, "a"), 2);
        assert!(!said(&s).contains("one"), "not shown before it goes");
        let next = after(&mut s, "a", &Ended::Done, true).unwrap();
        assert_eq!(next.text, "one\n\ntwo");
        assert_eq!(held(&s, "a"), 0);
    }

    #[test]
    fn a_stopped_turn_gives_what_it_held_back_to_the_composer() {
        let mut s = chat(true);
        send(&mut s, "one".into());
        s.edit = rune::TextEdit::new("typed");
        assert!(after(&mut s, "a", &Ended::Stopped, true).is_none());
        assert_eq!(s.edit.text, "one\n\ntyped");
    }

    #[test]
    fn a_refused_steer_leaves_the_timeline_and_waits_or_comes_back() {
        let mut s = chat(true);
        let shown = s.fold.borrow_mut().user("late", 0);
        let h = Held {
            text: "late".into(),
            images: Vec::new(),
        };
        answered(&mut s, "a", h.clone(), &shown, Err("busy".into()));
        assert!(!said(&s).contains("late"));
        assert_eq!(held(&s, "a"), 1, "the turn still runs");
        let mut s = chat(false);
        let shown = s.fold.borrow_mut().user("late", 0);
        answered(&mut s, "a", h, &shown, Err("no turn".into()));
        assert_eq!(s.edit.text, "late", "the turn was over");
    }

    #[test]
    fn a_chat_left_mid_turn_sends_what_it_held_when_the_turn_ends_well() {
        let mut s = chat(true);
        send(&mut s, "later".into());
        s.new_session();
        assert!(crate::away::running(&s, "a"));
        assert!(crate::away::ended(&mut s, "a", Ended::Done));
        assert!(crate::away::running(&s, "a"), "it runs the held message");
        assert_eq!(held(&s, "a"), 0);
        s.open_session("a", "/p");
        assert!(said(&s).contains("later"));
        assert!(s.live);
    }

    #[test]
    fn what_a_turn_away_gave_back_waits_for_its_chat() {
        let mut s = chat(false);
        s.session = None;
        hold(
            &mut s,
            "a",
            Held {
                text: "x".into(),
                images: Vec::new(),
            },
        );
        assert!(after(&mut s, "a", &Ended::Failed("e".into()), false).is_none());
        restore(&mut s, "a");
        assert_eq!(s.edit.text, "x");
    }
}
