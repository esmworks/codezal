//! Messages sent while the chat's turn runs. An agent that takes steering gets one in that turn: it shows at once
//! and goes out as `_session/steering`. An agent that takes none, or a message the turn could not take, is held:
//! a turn that ends well sends what is held as the next message, one stopped or failed gives it back to the
//! composer, as the terminal UI does.

use std::collections::{HashMap, HashSet};

use opencode_kit::model::Attachment;
use rune::{El, Tx, col, row, text};
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::fold::Ended;
use crate::host::Host;

mod words;

/// How long a message sent into the turn may wait before the composer says what it waits for. The agent takes one
/// sent while the model writes at once, so only one held up by a running command or a question is told.
const ON_THE_WAY_AFTER_MS: i64 = 1500;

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
    /// When each message sent into a chat's turn went, until the agent answers for it.
    flying: HashMap<String, Vec<i64>>,
    /// Chats whose composer says a refused message goes when the turn ends, so a turn that ends otherwise says
    /// where it went instead.
    refused: HashSet<String>,
    /// What the open chat's line under the composer last said, so it is drawn again when time alone changes it.
    told: Option<String>,
    /// Where the last message the open chat's turn did not take went; said under the composer, which it is about,
    /// until the next message is sent or the chat is left.
    pub note: Option<String>,
}

/// Whether the open chat's line under the composer has to be drawn again at this frame. Time alone changes it (a
/// sent message waits long enough to be told), and nothing else wakes the window meanwhile, so it asks to be woken
/// for the next change.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    let now = s.now_ms;
    let line = line(s, now);
    let changed = line != s.steer.told;
    s.steer.told = line;
    let session = s.session.as_deref().unwrap_or_default();
    let message = s
        .steer
        .flying
        .get(session)
        .and_then(|list| {
            list.iter()
                .map(|at| at + ON_THE_WAY_AFTER_MS - now)
                .filter(|left| *left > 0)
                .min()
        })
        .filter(|_| s.live);
    if let Some(after) = message {
        tx.wake_after(std::time::Duration::from_millis(after.max(1) as u64));
    }
    changed
}

/// What the line under the open chat's composer says at `now`: what became of the messages sent while its turn
/// ran. The running step itself is not told there: the timeline already shows it.
fn line(s: &Host, now: i64) -> Option<String> {
    let session = s.session.as_deref()?;
    let n = held(s, session);
    if n > 0 {
        Some(words::held_messages(n))
    } else {
        let late = waiting_long(s, session, now);
        (late > 0 && s.live).then(|| words::on_the_way(late))
    }
}

/// Sends `text` (with the pictures going out) into the open chat's running turn, or holds it for its end.
pub fn send(s: &mut Host, text: String) {
    let Some(session) = s.session.clone() else {
        return;
    };
    let images = crate::attach::sending(s);
    if s.peer().is_some_and(|p| p.steering) {
        let now = s.now_ms;
        let shown = s.fold.user_with(&text, &images, now);
        s.steer.flying.entry(session.clone()).or_default().push(now);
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

/// Holds `text` (with the pictures going out) for the end of the open chat's running turn, whatever the agent
/// takes: ⌘Return asks for that when a message is not meant to change the turn under way.
pub fn queue(s: &mut Host, text: String) {
    let Some(session) = s.session.clone() else {
        return;
    };
    let images = crate::attach::sending(s);
    hold(s, &session, Held { text, images });
}

/// The open chat's held messages go back to the composer, to be changed or sent another way.
pub fn take_back(s: &mut Host) {
    let Some(session) = s.session.clone() else {
        return;
    };
    s.steer.refused.remove(&session);
    if let Some(h) = s.steer.held.remove(&session).and_then(join) {
        give_back(s, h);
    }
}

/// The open chat's held messages are dropped: they will not be sent.
pub fn clear(s: &mut Host) {
    if let Some(session) = s.session.clone() {
        s.steer.held.remove(&session);
        s.steer.refused.remove(&session);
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
    if let Some(list) = s.steer.flying.get_mut(session)
        && !list.is_empty()
    {
        list.remove(0);
    }
    let Err(why) = result else {
        return;
    };
    let current = s.session.as_deref() == Some(session);
    if current {
        s.fold.unsay(shown);
    } else {
        crate::away::unsay(s, session, shown);
    }
    if (current && s.live) || crate::away::running(s, session) {
        hold(s, session, h);
        if current {
            s.steer.note = Some(words::steer_held(&why));
            s.steer.refused.insert(session.to_owned());
        }
    } else if current {
        // The turn is over, which is all the agent's refusal says; its wording would only puzzle.
        give_back(s, h);
        s.steer.note = Some(words::turn_ended_first().to_owned());
    } else {
        s.steer.back.insert(session.to_owned(), h);
    }
}

/// What chat `session` held, as its turn ends `how`: the next message to send when the turn ended well. Otherwise
/// it goes back to the composer (`current`), or waits for the chat to be opened again.
pub fn after(s: &mut Host, session: &str, how: &Ended, current: bool) -> Option<Held> {
    s.steer.flying.remove(session);
    let refused = s.steer.refused.remove(session);
    let joined = join(s.steer.held.remove(session)?)?;
    if *how == Ended::Done {
        if refused && current {
            s.steer.note = None;
        }
        return Some(joined);
    }
    if current {
        give_back(s, joined);
        if refused {
            s.steer.note = Some(words::turn_ended_first().to_owned());
        }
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
    s.steer.flying.remove(session);
    s.steer.refused.remove(session);
}

/// The reason an agent gave for refusing a message: JSON-RPC's own message ("Invalid request") says only the kind,
/// and the agent's words are in its data.
pub fn refusal(e: &codezal_protocol::RpcError) -> Option<String> {
    e.data
        .as_ref()?
        .get("details")?
        .as_str()
        .filter(|d| !d.trim().is_empty())
        .map(str::to_owned)
}

/// How many messages sent into chat `session`'s turn have waited long enough to be told about at `now`.
fn waiting_long(s: &Host, session: &str, now: i64) -> usize {
    s.steer.flying.get(session).map_or(0, |list| {
        list.iter()
            .filter(|at| now - **at >= ON_THE_WAY_AFTER_MS)
            .count()
    })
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

/// The line under the composer while the open chat holds messages, or has sent some into its turn that wait for a
/// running step to end, after where the last message the turn did not take went.
pub fn waiting(s: &Host, p: &Pal) -> Option<El> {
    let note = s.steer.note.as_ref().map(|n| {
        text(n.clone())
            .key("composer-note")
            .font(crate::settings::view::style(12.0, 400.0))
            .color(p.muted)
            .wrap()
            .w_full()
            .px(14.0)
            .pb(8.0)
    });
    let rest = held_bar(s, p).or_else(|| lines(s, p));
    match (note, rest) {
        (Some(note), Some(rest)) => {
            Some(col().key("composer-notes").w_full().child(note).child(rest))
        }
        (note, rest) => note.or(rest),
    }
}

fn lines(s: &Host, p: &Pal) -> Option<El> {
    let words = line(s, s.now_ms)?;
    let mut column = col()
        .key("composer-held")
        .px(14.0)
        .pb(8.0)
        .gap(2.0)
        .w_full();
    for (i, said) in words.lines().enumerate() {
        column = column.child(
            text(said.to_owned())
                .key(format!("line-{i}"))
                .font(crate::settings::view::style(12.0, 400.0))
                .color(p.muted)
                .wrap()
                .w_full(),
        );
    }
    Some(column)
}

/// The messages the open chat holds for the end of its turn: how many, the start of the first, and buttons to take
/// them back into the composer or drop them.
fn held_bar(s: &Host, p: &Pal) -> Option<El> {
    let list = s.steer.held.get(s.session.as_deref()?)?;
    let first = list.first()?;
    let preview: String = first
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect();
    let small = crate::settings::view::style(12.0, 400.0);
    let action = |key: &str, label: &str| {
        text(label.to_owned())
            .key(key.to_owned())
            .font(crate::settings::view::style(12.0, 500.0))
            .color(p.text)
            .px(6.0)
            .py(2.0)
            .radius(5.0)
            .hover(p.hover)
            .role("button")
    };
    Some(
        row()
            .key("composer-held")
            .px(14.0)
            .pb(8.0)
            .gap(8.0)
            .w_full()
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(words::held_messages(list.len()))
                            .font(small)
                            .color(p.muted)
                            .truncate(),
                    )
                    .child(text(preview).font(small).color(p.faint).truncate()),
            )
            .child(action("held-back", words::held_back()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    take_back(s);
                    tx.instant();
                },
            ))
            .child(action("held-clear", words::held_clear()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    clear(s);
                    tx.instant();
                },
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::fold::Fold;

    fn chat(live: bool) -> Host {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.fold = Fold::new("a");
        s.live = live;
        s
    }

    fn said(s: &Host) -> String {
        format!("{:?}", s.fold.transcript.messages)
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
        let shown = s.fold.user("late", 0);
        let h = Held {
            text: "late".into(),
            images: Vec::new(),
        };
        answered(&mut s, "a", h.clone(), &shown, Err("busy".into()));
        assert!(!said(&s).contains("late"));
        assert_eq!(held(&s, "a"), 1, "the turn still runs");
        let mut s = chat(false);
        let shown = s.fold.user("late", 0);
        answered(&mut s, "a", h, &shown, Err("no turn".into()));
        assert_eq!(s.edit.text, "late", "the turn was over");
    }

    #[test]
    fn a_message_the_turn_ended_before_taking_comes_back_saying_so_in_the_window_s_words() {
        let mut s = chat(false);
        let shown = s.fold.user("late", 0);
        let h = Held {
            text: "late".into(),
            images: Vec::new(),
        };
        answered(
            &mut s,
            "a",
            h,
            &shown,
            Err("the turn ended before the message could be added".into()),
        );
        assert_eq!(s.edit.text, "late");
        assert_eq!(
            s.steer.note.as_deref(),
            Some(words::turn_ended_first()),
            "the agent's wording is not shown"
        );
    }

    #[test]
    fn a_refused_message_held_for_a_turn_that_is_then_stopped_says_it_came_back() {
        let mut s = chat(true);
        let shown = s.fold.user("late", 0);
        let h = Held {
            text: "late".into(),
            images: Vec::new(),
        };
        answered(&mut s, "a", h, &shown, Err("a hook said no".into()));
        assert!(s.steer.note.as_deref().unwrap().contains("a hook said no"));
        assert!(after(&mut s, "a", &Ended::Stopped, true).is_none());
        assert_eq!(s.edit.text, "late");
        assert_eq!(s.steer.note.as_deref(), Some(words::turn_ended_first()));
    }

    #[test]
    fn a_message_waiting_on_a_running_step_is_told_only_after_a_moment_and_until_it_is_taken() {
        let mut s = chat(true);
        s.steer.flying.entry("a".into()).or_default().push(1_000);
        assert_eq!(waiting_long(&s, "a", 1_000 + ON_THE_WAY_AFTER_MS - 1), 0);
        assert_eq!(waiting_long(&s, "a", 1_000 + ON_THE_WAY_AFTER_MS), 1);
        let shown = s.fold.user("now", 0);
        let h = Held {
            text: "now".into(),
            images: Vec::new(),
        };
        answered(&mut s, "a", h, &shown, Ok(()));
        assert_eq!(waiting_long(&s, "a", i64::MAX / 2), 0);
        s.steer.flying.entry("a".into()).or_default().push(0);
        after(&mut s, "a", &Ended::Stopped, true);
        assert_eq!(
            waiting_long(&s, "a", i64::MAX / 2),
            0,
            "a turn's end forgets it"
        );
    }

    #[test]
    fn a_sent_message_is_told_once_it_has_waited_a_moment() {
        let mut s = chat(true);
        s.now_ms = 0;
        s.steer.flying.entry("a".into()).or_default().push(0);
        assert_eq!(line(&s, 0), None);
        s.now_ms = ON_THE_WAY_AFTER_MS;
        assert!(line(&s, s.now_ms).is_some());
    }

    #[test]
    fn a_queued_message_waits_for_the_turn_and_can_be_taken_back_or_dropped() {
        let mut s = chat(true);
        queue(&mut s, "after this".into());
        assert_eq!(held(&s, "a"), 1);
        assert!(
            !said(&s).contains("after this"),
            "it is not added to the turn"
        );
        take_back(&mut s);
        assert_eq!(held(&s, "a"), 0);
        assert_eq!(s.edit.text, "after this");
        queue(&mut s, "again".into());
        clear(&mut s);
        assert_eq!(held(&s, "a"), 0);
        assert_eq!(s.edit.text, "after this", "dropped, not given back");
    }

    #[test]
    fn the_agent_s_reason_is_read_from_the_error_s_data() {
        let e = codezal_protocol::RpcError::invalid_request("the turn has ended");
        assert_eq!(refusal(&e).as_deref(), Some("the turn has ended"));
        assert_eq!(refusal(&codezal_protocol::RpcError::new(-1, "x")), None);
    }

    #[test]
    fn a_chat_left_mid_turn_sends_what_it_held_when_the_turn_ends_well() {
        let mut s = chat(true);
        send(&mut s, "later".into());
        s.new_session();
        assert!(crate::away::running(&s, "a"));
        assert!(crate::away::ended(&mut s, "a", Ended::Done, Vec::new()));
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
