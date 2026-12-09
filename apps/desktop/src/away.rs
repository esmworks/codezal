//! Chats left while their turn runs. Leaving one neither stops the turn nor closes its session: what the chat shows
//! is kept here and the turn's news goes on into it, so going back finds it as it is, still running or done. Its
//! agent keeps running for it, and what it asks the person waits for them to come back. A turn that ends while its
//! chat is away closes the session, as leaving it would have.

use std::collections::{HashMap, HashSet};

use codezal_protocol::SessionNotification;

use crate::agent::Ask;
use crate::choices::Choices;
use crate::fold::{Ended, Fold};
use crate::host::Host;

/// A chat left mid-turn.
pub struct Away {
    fold: Fold,
    /// Its agent; `None` for Codezal's own.
    agent: Option<String>,
    cwd: String,
    choices: Option<Choices>,
}

#[derive(Default)]
pub struct State {
    chats: HashMap<String, Away>,
}

/// Whether chat `session`'s turn runs while another chat is shown.
pub fn running(s: &Host, session: &str) -> bool {
    s.away.chats.contains_key(session)
}

/// Whether a chat left still runs its turn.
pub fn any(s: &Host) -> bool {
    !s.away.chats.is_empty()
}

/// The agents a chat left still runs a turn on, which stay running for it.
pub fn busy(s: &Host) -> HashSet<String> {
    s.away
        .chats
        .values()
        .filter_map(|a| a.agent.clone())
        .collect()
}

/// Keeps the chat shown, when its turn runs, as the window leaves it; true when it was kept, and its session is to
/// be left open.
pub fn keep(s: &mut Host) -> bool {
    let Some(session) = s.session.clone() else {
        return false;
    };
    if !s.live || s.opening {
        return false;
    }
    let fold = std::mem::replace(&mut s.fold, Fold::new(crate::host::DRAFT));
    let choices = match s.choices.open.take() {
        Some((open, c)) if open == session => Some(c),
        other => {
            s.choices.open = other;
            None
        }
    };
    s.away.chats.insert(
        session,
        Away {
            fold,
            agent: s.chat_agent.clone(),
            cwd: s.cwd.clone(),
            choices,
        },
    );
    true
}

/// Opens chat `id` again as it was left, when it is away; true when it was.
pub fn back(s: &mut Host, id: &str) -> bool {
    let Some(away) = s.away.chats.remove(id) else {
        return false;
    };
    s.cwd = away.cwd;
    s.fold = away.fold;
    if let Some(c) = away.choices {
        s.choices.open = Some((id.to_owned(), c));
    }
    s.session = Some(id.to_owned());
    s.live = true;
    s.opening = false;
    s.settled = true;
    true
}

/// Folds news of a chat that is away into what it shows; true when it was one.
pub fn update(s: &mut Host, n: &SessionNotification) -> bool {
    let now = s.now_ms;
    let Some(away) = s.away.chats.get_mut(n.session_id.as_str()) else {
        return false;
    };
    away.fold.apply(&n.update, now);
    true
}

/// The end of the turn of a chat that is away: it shows the end, and its session is closed; true when it was one.
pub fn ended(s: &mut Host, session: &str, how: Ended) -> bool {
    let Some(mut away) = s.away.chats.remove(session) else {
        return false;
    };
    // What the chat held for the end of its turn goes as its next message, and the chat stays away running it.
    if let Some(next) = crate::steer::after(s, session, &how, false) {
        let now = s.now_ms;
        away.fold.end(how, now);
        away.fold.user_with(&next.text, &next.images, now);
        s.away.chats.insert(session.to_owned(), away);
        s.ask(Ask::Prompt {
            session: session.to_owned(),
            text: next.text,
            images: next.images,
        });
        return true;
    }
    away.fold.end(how, s.now_ms);
    finish(s, session, away.agent);
    true
}

/// Takes back a message the agent refused from a chat that is away.
pub fn unsay(s: &mut Host, session: &str, shown: &str) {
    if let Some(away) = s.away.chats.get_mut(session) {
        away.fold.unsay(shown);
    }
}

/// Stops the turn of chat `session` when it is away, as when the chat is deleted.
pub fn stop(s: &mut Host, session: &str) {
    crate::steer::forget(s, session);
    if let Some(away) = s.away.chats.remove(session) {
        s.ask(Ask::Cancel {
            session: session.to_owned(),
        });
        finish(s, session, away.agent);
    }
}

/// Agent `agent` (Codezal's own for `None`) stopped: the turns of its chats that are away end with `why`.
pub fn gone(s: &mut Host, agent: Option<&str>, why: &str) {
    let now = s.now_ms;
    let ids: Vec<String> = s
        .away
        .chats
        .iter()
        .filter(|(_, a)| a.agent.as_deref() == agent)
        .map(|(id, _)| id.clone())
        .collect();
    for id in ids {
        if let Some(mut away) = s.away.chats.remove(&id) {
            away.fold.end(Ended::Failed(why.to_owned()), now);
            forget_asks(s, &id);
        }
    }
}

/// Closes the session of a turn that is over while its chat is away, drops what it asked the person, and stops its
/// agent when no chat needs it now.
fn finish(s: &mut Host, session: &str, agent: Option<String>) {
    s.ask(Ask::Close {
        session: session.to_owned(),
    });
    forget_asks(s, session);
    if let Some(name) = agent {
        let busy = busy(s);
        let keep = s.chat_agent.clone();
        s.pool.retire(&name, keep.as_deref(), &busy);
    }
}

fn forget_asks(s: &mut Host, session: &str) {
    let gone: Vec<String> = s
        .pending
        .iter()
        .filter(|p| p.session() == session)
        .map(|p| p.id().to_owned())
        .collect();
    s.pending.retain(|p| p.session() != session);
    for id in gone {
        s.permissions.remove(&id);
        s.questions.remove(&id);
    }
}

/// What the person was asked by the chats that are away stays for when they come back; the rest goes.
pub fn keep_asks(s: &mut Host) {
    let kept: HashSet<String> = s
        .pending
        .iter()
        .filter(|p| s.away.chats.contains_key(p.session()))
        .map(|p| p.id().to_owned())
        .collect();
    s.pending.retain(|p| kept.contains(p.id()));
    s.permissions.retain(|id, _| kept.contains(id));
    s.questions.retain(|id, _| kept.contains(id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn news(session: &str, text: &str) -> SessionNotification {
        serde_json::from_value(json!({"sessionId": session, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}))
        .unwrap()
    }

    fn said(s: &Host) -> String {
        format!("{:?}", s.fold.transcript.messages)
    }

    #[test]
    fn a_chat_left_mid_turn_goes_on_and_is_found_as_it_is() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.fold = Fold::new("a");
        s.fold.user("hello", 0);
        s.live = true;
        s.new_session();
        assert!(running(&s, "a"));
        assert!(s.session.is_none() && !s.live);
        // Its news goes on into it while another chat is shown.
        assert!(update(&mut s, &news("a", "still working")));
        assert!(!update(&mut s, &news("b", "other")));
        s.open_session("a", "/p");
        assert_eq!(s.session.as_deref(), Some("a"));
        assert!(s.live && !s.opening);
        assert!(said(&s).contains("still working"));
        assert!(!running(&s, "a"));
    }

    #[test]
    fn a_turn_that_ends_away_is_over_and_its_chat_opens_from_the_agent() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.live = true;
        s.new_session();
        assert!(ended(&mut s, "a", Ended::Done));
        assert!(!running(&s, "a"));
        assert!(!ended(&mut s, "a", Ended::Done));
        s.open_session("a", "/p");
        assert!(s.opening, "it is loaded again");
    }

    #[test]
    fn a_chat_left_with_nothing_running_is_not_kept() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.new_session();
        assert!(!running(&s, "a"));
    }

    #[test]
    fn its_agent_stopping_ends_its_turn() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.chat_agent = Some("claude".into());
        s.live = true;
        s.leave();
        assert_eq!(busy(&s), HashSet::from(["claude".to_owned()]));
        gone(&mut s, None, "codezal stopped");
        assert!(running(&s, "a"), "only its own agent's stop ends it");
        gone(&mut s, Some("claude"), "stopped");
        assert!(!running(&s, "a"));
    }
}
