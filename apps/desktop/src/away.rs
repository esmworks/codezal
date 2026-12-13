//! Chats left while their turn runs. Leaving one neither stops the turn nor closes its session: what the chat shows
//! is kept here and the turn's news goes on into it, so going back finds it as it is, still running or done. Its
//! agent keeps running for it, and what it asks the person waits for them to come back. A turn that ends while its
//! chat is away closes the session, as leaving it would have.
//!
//! A chat whose agent left a command running in the background (see [`crate::detached`]) is kept the same way, with
//! or without a turn: closing its session would stop the command, and the news the agent gives when it ends would
//! never come. Once nothing runs in it and it has been quiet a while, its session is closed.

use std::collections::{HashMap, HashSet};

use opencode_kit::model::{Message, Part, ToolStatus};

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
    /// Its turn runs; without one it is kept for what runs in the background.
    live: bool,
    /// The clock when it last had news.
    heard: f64,
    /// The clock when Codezal's own agent was last asked for its commands, while it is kept for them.
    asked: f64,
    /// The clock when nothing was first seen running in it, while it is kept for its background work.
    idle: Option<f64>,
    /// The agent wrote into it while no turn of the person's ran: the answer to a command's end.
    spoke: bool,
}

/// How long a chat kept for its background work stays after the work ended with no news: the agent answers a
/// command's end with a turn of its own, which this leaves the time to begin.
const QUIET: f64 = 60.0;
/// How often Codezal's own agent is asked for the commands of a chat kept for them.
const ASK_EVERY: f64 = 10.0;

#[derive(Default)]
pub struct State {
    chats: HashMap<String, Away>,
}

/// Whether chat `session`'s turn runs while another chat is shown.
pub fn running(s: &Host, session: &str) -> bool {
    s.away.chats.contains_key(session)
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
    let waits = s.detached.runs(&session);
    if (!s.live && !waits) || s.opening {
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
            live: s.live,
            heard: s.clock,
            asked: s.clock,
            idle: None,
            spoke: false,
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
    s.live = away.live;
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
    away.heard = s.clock;
    away.spoke |= !away.live;
    true
}

/// The end of the turn of a chat that is away: it shows the end, and its session is closed; true when it was one.
pub fn ended(s: &mut Host, session: &str, how: Ended, found: Vec<serde_json::Value>) -> bool {
    let Some(mut away) = s.away.chats.remove(session) else {
        return false;
    };
    // What the chat held for the end of its turn goes as its next message, and the chat stays away running it.
    if let Some(next) = crate::steer::after(s, session, &how, false) {
        let now = s.now_ms;
        away.fold.end(how, now);
        away.fold.found(found);
        away.fold.user_with(&next.text, &next.images, now);
        let cwd = Some(away.cwd.clone());
        s.away.chats.insert(session.to_owned(), away);
        s.ask(Ask::Prompt {
            session: session.to_owned(),
            text: next.text,
            images: next.images,
            cwd,
        });
        return true;
    }
    away.fold.end(how, s.now_ms);
    away.fold.found(found);
    if s.detached.runs(session) {
        away.live = false;
        away.heard = s.clock;
        away.idle = None;
        s.away.chats.insert(session.to_owned(), away);
        return true;
    }
    finish(s, session, away.agent);
    true
}

/// Closes the chats kept only for their background work once it ended and they have been quiet a while.
pub fn tick(s: &mut Host, tx: &mut rune::Tx) {
    if s.away.chats.values().any(|a| !a.live) {
        tx.wake_after(std::time::Duration::from_secs(5));
    }
    release(s);
}

fn release(s: &mut Host) {
    let clock = s.clock;
    // Codezal's own agent says what runs only when asked; another's says it in its updates.
    let due: Vec<String> = s
        .away
        .chats
        .iter_mut()
        .filter(|(_, a)| !a.live && a.agent.is_none() && clock - a.asked >= ASK_EVERY)
        .map(|(id, a)| {
            a.asked = clock;
            id.clone()
        })
        .collect();
    for session in due {
        s.ask(Ask::Jobs { session });
    }
    // The quiet is counted from the later of its last news and the moment nothing ran: an end that is no update
    // (Codezal's own command, seen ended in its list) leaves the agent's answer the time to begin.
    let mut done = Vec::new();
    for (id, a) in s.away.chats.iter_mut().filter(|(_, a)| !a.live) {
        if s.detached.runs(id) || calls_run(&a.fold) {
            a.idle = None;
            continue;
        }
        let idle = *a.idle.get_or_insert(clock);
        if clock - idle.max(a.heard) >= QUIET {
            done.push(id.clone());
        }
    }
    for id in done {
        if let Some(mut away) = s.away.chats.remove(&id) {
            away.fold.end(Ended::Done, s.now_ms);
            if away.spoke {
                told(s, &id);
            }
            finish(s, &id, away.agent);
        }
    }
}

/// What the agent wrote into a chat kept for its background work is news, as the end of a turn is: the chat moves
/// up the list, and the person is told.
fn told(s: &mut Host, session: &str) {
    if let Some(c) = s.record.get(session) {
        let (agent, cwd) = (c.agent.clone(), c.cwd.clone());
        let now = chrono::Utc::now().to_rfc3339();
        s.record.touch(session, &agent, &cwd, None, &now);
        s.store_record();
    }
    crate::notify::tell(s, session, crate::notify::News::Ended(&Ended::Done));
    crate::sidebar::unseen(s, session, &Ended::Done);
    s.ask(Ask::List);
}

/// Whether a call of the chat's last reply still runs: the agent's own turn goes on.
fn calls_run(fold: &Fold) -> bool {
    let last = fold.transcript.messages.iter().rev().find_map(|m| match m {
        Message::Assistant(a) => Some(a),
        _ => None,
    });
    last.is_some_and(|a| {
        a.parts.iter().any(|p| {
            matches!(
                p,
                Part::Tool {
                    status: ToolStatus::Pending | ToolStatus::Running,
                    ..
                }
            )
        })
    })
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
            s.detached.forget(&id);
        }
    }
}

/// Closes the session of a turn that is over while its chat is away, drops what it asked the person, and stops its
/// agent when no chat needs it now.
fn finish(s: &mut Host, session: &str, agent: Option<String>) {
    s.ask(Ask::Close {
        session: session.to_owned(),
    });
    s.detached.forget(session);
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
        assert!(ended(&mut s, "a", Ended::Done, Vec::new()));
        assert!(!running(&s, "a"));
        assert!(!ended(&mut s, "a", Ended::Done, Vec::new()));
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

    /// A command of chat `session` that went on in the background, as Claude Code's agent tells of it.
    fn detach(s: &mut Host, session: &str) {
        for u in [
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "watch", "kind": "execute",
                "status": "pending", "_meta": {"terminal_info": {"terminal_id": "t1"}}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"}),
        ] {
            s.detached
                .note(session, &serde_json::from_value(u).unwrap());
        }
    }

    fn exit(s: &mut Host, session: &str) {
        let u = json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
            "_meta": {"terminal_exit": {"terminal_id": "t1", "exit_code": null, "signal": null}}});
        s.detached
            .note(session, &serde_json::from_value(u).unwrap());
    }

    #[test]
    fn a_chat_left_while_its_background_command_runs_is_kept_until_it_ends_and_goes_quiet() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        detach(&mut s, "a");
        s.new_session();
        assert!(running(&s, "a"), "closing it would stop the command");
        release(&mut s);
        assert!(running(&s, "a"));
        exit(&mut s, "a");
        // The agent's turn that answers the end has time to begin.
        release(&mut s);
        assert!(running(&s, "a"));
        s.clock += QUIET;
        release(&mut s);
        assert!(!running(&s, "a"));
    }

    #[test]
    fn a_chat_kept_for_codezal_s_command_waits_after_the_list_shows_it_ended() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        let list = |v: serde_json::Value| Ok(serde_json::from_value(v).unwrap());
        s.detached.listed(
            "a",
            &list(json!({"jobs": [{"id": "bg1", "command": "make", "path": "/tmp/o", "seconds": 1.0, "bytes": 0}]})),
        );
        s.new_session();
        assert!(running(&s, "a"));
        // Long after its last news, the list shows the command ended: no update says so.
        s.clock += 10.0 * QUIET;
        s.detached.listed("a", &list(json!({"jobs": []})));
        release(&mut s);
        assert!(
            running(&s, "a"),
            "the agent's answer to the end has time to begin"
        );
        s.clock += QUIET;
        release(&mut s);
        assert!(!running(&s, "a"));
    }

    #[test]
    fn a_turn_that_ends_away_leaves_its_chat_kept_for_its_background_command() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.live = true;
        s.new_session();
        detach(&mut s, "a");
        assert!(ended(&mut s, "a", Ended::Done, Vec::new()));
        assert!(running(&s, "a"));
        s.open_session("a", "/p");
        assert!(!s.live, "no turn runs in it");
        assert!(!s.opening, "it is found as it is");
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
