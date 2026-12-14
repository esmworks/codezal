//! The row under each of the person's messages: Copy, Go back to here, and Branch from here.
//!
//! In a chat of Codezal's, going back and branching name a message by its place in codezal's history. That history
//! holds messages the window shows otherwise or not at all (news the agent put in for the model), so the window's
//! messages are matched to codezal's list by their words, in order. A message with no match, or one sent while its
//! turn still runs, shows Copy alone: a wrong place would cut the conversation somewhere else.
//!
//! In a chat on another agent a message is named by the cursor the agent announced before it (see
//! [`crate::cursors`]), and only branching is the agent's: going back branches there too, and the branch takes
//! the chat's place in the list. The chat gone back from stays in the agent's own history.

use std::collections::HashMap;

use opencode_kit::model::Message;
use rune::{El, TextEdit, Tx, icon, row};
use serde_json::Value;
use session_view::palette::Pal;
use session_view::timeline::user_menu_button;

use crate::agent::{Ask, At};
use crate::fold::Fold;
use crate::host::Host;
use crate::{icons, words};

#[derive(Default)]
pub struct State {
    /// The session the places were read for, and each shown message's place in its history, by message id.
    places: Option<(String, HashMap<String, usize>)>,
    /// The history changed since the places were read.
    stale: bool,
    asking: bool,
    /// Going back or branching is on its way; the buttons wait for it.
    busy: bool,
    /// A branch asked of another agent: the chat it is of, the message branched at, and whether it takes that
    /// chat's place, as going back does. The agent's answer holds neither the message nor what it was for.
    branching: Option<Branching>,
    /// Moves on whenever what the rows show changes, for the timeline to build them again.
    version: u64,
}

struct Branching {
    from: String,
    text: String,
    replaces: bool,
    /// The branch goes on after a reply, so no message goes into its composer.
    after_reply: bool,
}

/// What the rows can do changed: another agent said where a message can be branched at.
pub fn moved(s: &mut Host) {
    s.prompts.version += 1;
}

/// The session's history changed (it opened, a turn ended): its places are read again.
pub fn changed(s: &mut Host) {
    s.prompts.stale = true;
}

/// The agent stopped: what was asked of it is not coming.
pub fn gone(s: &mut Host) {
    s.prompts.asking = false;
    s.prompts.busy = false;
    s.prompts.version += 1;
}

/// Asks for the open chat's places when they are not known, while nothing is running in it.
pub fn tick(s: &mut Host) {
    // Going back and branching are Codezal's agent's; without places the messages offer neither.
    let Some(session) = s.session.clone().filter(|_| !s.foreign()) else {
        return;
    };
    let known = s
        .prompts
        .places
        .as_ref()
        .is_some_and(|(id, _)| *id == session);
    if s.opening || s.live || s.prompts.asking || s.prompts.busy || (known && !s.prompts.stale) {
        return;
    }
    s.prompts.asking = true;
    s.prompts.stale = false;
    s.ask(Ask::Checkpoints { session });
}

/// Takes codezal's list of the person's messages and matches the shown ones to it.
pub fn taken(s: &mut Host, session: String, result: Result<Value, String>) {
    s.prompts.asking = false;
    if s.session.as_deref() != Some(session.as_str()) {
        return;
    }
    let points: Vec<(usize, String)> = result
        .ok()
        .and_then(|v| v.get("checkpoints")?.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let index = c["index"].as_u64()?;
            // The timeline shows a message's pictures, not the line naming them.
            let text = crate::attach::without_labels(crate::handoff::strip(c["text"].as_str()?));
            Some((usize::try_from(index).ok()?, text.to_owned()))
        })
        .collect();
    // A moved chat's conversation before this session is none of its places.
    let fold = &s.fold;
    let shown: Vec<(String, String)> = fold
        .transcript
        .messages
        .iter()
        .skip(fold.earlier)
        .filter_map(|m| match m {
            Message::User { id, text } => Some((id.clone(), text.clone())),
            _ => None,
        })
        .collect();
    s.prompts.places = Some((session, matched(&shown, &points)));
    s.prompts.version += 1;
}

/// Each shown message's place: the next of codezal's messages, in order, that says the same words. One that
/// matches none keeps no place, and the next shown message looks on from where the last match was.
fn matched(shown: &[(String, String)], points: &[(usize, String)]) -> HashMap<String, usize> {
    let words = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut places = HashMap::new();
    let mut from = 0;
    for (id, text) in shown {
        let text = words(text);
        let rest = points.get(from..).unwrap_or_default();
        if let Some((n, (point, _))) = rest.iter().enumerate().find(|(_, (_, t))| words(t) == text)
        {
            places.insert(id.clone(), *point);
            from += n + 1;
        }
    }
    places
}

fn place(s: &Host, id: &str) -> Option<(String, At)> {
    if s.foreign() {
        let session = s.session.clone()?;
        let cursor = s.fold.cursors.before(id)?.to_owned();
        return Some((session, At::Cursor(cursor)));
    }
    let (session, places) = s.prompts.places.as_ref()?;
    (s.session.as_deref() == Some(session.as_str()))
        .then(|| places.get(id).map(|&i| (session.clone(), At::Index(i))))
        .flatten()
}

/// The words of the person's message `id`.
fn said(s: &Host, id: &str) -> Option<String> {
    s.fold.transcript.messages.iter().find_map(|m| match m {
        Message::User { id: i, text } if i == id => Some(text.clone()),
        _ => None,
    })
}

fn rewind(s: &mut Host, id: &str, tx: &mut Tx) {
    let Some((session, at)) = place(s, id) else {
        return;
    };
    let index = match at {
        At::Index(index) => index,
        other @ (At::Cursor(_) | At::End) => return branch(s, session, other, id, true, tx),
    };
    // The agent sends what is left of the history before it answers, as it does when a chat opens.
    s.fold = Fold::replay(&session);
    s.fold.kept = crate::turn_files::kept(&session);
    crate::handoff::reopen(s, &session);
    s.prompts.busy = true;
    s.prompts.version += 1;
    s.ask(Ask::Rewind { session, index });
    tx.instant();
}

/// The answer to going back: the message gone back to goes into the composer, if nothing is typed there.
pub fn rewound(s: &mut Host, session: String, result: Result<Value, String>) {
    s.prompts.busy = false;
    s.prompts.version += 1;
    if s.session.as_deref() != Some(session.as_str()) {
        return;
    }
    match result {
        Ok(v) => {
            s.fold.replayed(s.now_ms);
            let text = crate::handoff::went_back(
                s,
                &session,
                v.get("text").and_then(Value::as_str).unwrap_or_default(),
            );
            put_back(s, text);
            changed(s);
            s.ask(Ask::List);
        }
        Err(why) => {
            // The history was cleared for the one the agent would have sent; it is read again as it is.
            let cwd = s.cwd.clone();
            s.open_session(&session, &cwd);
            s.choices.error = Some(format!("{}: {why}", words::cannot_rewind()));
        }
    }
}

fn fork(s: &mut Host, id: &str, tx: &mut Tx) {
    if let Some((session, at)) = place(s, id) {
        branch(s, session, at, id, false, tx);
    }
}

fn branch(s: &mut Host, session: String, at: At, id: &str, replaces: bool, tx: &mut Tx) {
    s.prompts.busy = true;
    s.prompts.version += 1;
    s.prompts.branching = Some(Branching {
        from: session.clone(),
        text: said(s, id).unwrap_or_default(),
        replaces,
        after_reply: false,
    });
    let cwd = s.cwd.clone();
    s.ask(Ask::Fork { session, at, cwd });
    tx.instant();
}

/// The answer to branching: the new chat opens, with the message branched at in the composer.
pub fn forked(s: &mut Host, cwd: String, result: Result<Value, String>) {
    s.prompts.busy = false;
    s.prompts.version += 1;
    let asked = s.prompts.branching.take();
    let opened = result.and_then(|v| {
        let id = v
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or("no session")?
            .to_owned();
        // A branch after a reply holds the message that came after it no more than the reply's own.
        if asked.as_ref().is_some_and(|b| b.after_reply) {
            return Ok((id, String::new()));
        }
        let text = v.get("text").and_then(Value::as_str).map(str::to_owned);
        Ok((
            id,
            text.or_else(|| asked.as_ref().map(|b| b.text.clone()))
                .unwrap_or_default(),
        ))
    });
    match opened {
        Ok((id, text)) => {
            // Another agent's chats are listed from the record: the branch is kept there, under the chat's title.
            // A moved chat's branch keeps the conversation before its session.
            if let Some(b) = &asked {
                let now = chrono::Utc::now().to_rfc3339();
                s.record.branch(&b.from, &id, b.replaces, &now);
                crate::handoff::branched(s, &b.from, &id, b.replaces);
                s.keep_record();
            }
            s.open_session(&id, &cwd);
            let text = crate::handoff::went_back(s, &id, &text).to_owned();
            put_back(s, &text);
            s.ask(Ask::List);
        }
        Err(why) => s.choices.error = Some(format!("{}: {why}", words::cannot_fork())),
    }
}

/// Where a chat of Codezal's can be branched to go on after reply `reply`: before the person's next message, or at
/// the end of the history after the last reply. None while something runs, in a chat on another agent (whose
/// cursors lie only before the person's messages), or when the next message has no known place.
pub fn after_reply(s: &Host, reply: &str) -> Option<(String, At)> {
    if s.foreign() || s.live || s.prompts.busy {
        return None;
    }
    let session = s.session.clone()?;
    let messages = &s.fold.transcript.messages;
    let at = messages.iter().position(|m| m.id() == reply)?;
    match messages.iter().skip(at + 1).find_map(|m| match m {
        Message::User { id, .. } => Some(id.as_str()),
        _ => None,
    }) {
        Some(next) => place(s, next),
        None => Some((session, At::End)),
    }
}

/// Starts a new chat with the conversation up to and including reply `reply`.
pub fn branch_after(s: &mut Host, reply: &str, tx: &mut Tx) {
    let Some((session, at)) = after_reply(s, reply) else {
        return;
    };
    s.prompts.busy = true;
    s.prompts.version += 1;
    s.prompts.branching = Some(Branching {
        from: session.clone(),
        text: String::new(),
        replaces: false,
        after_reply: true,
    });
    let cwd = s.cwd.clone();
    s.ask(Ask::Fork { session, at, cwd });
    tx.instant();
}

/// Puts `text` in the composer to send again or change, unless something is typed there already.
pub fn put_back(s: &mut Host, text: &str) {
    if s.edit.text.trim().is_empty() && !text.is_empty() {
        s.edit = TextEdit::new(text);
        s.edit.focused = true;
    }
}

fn copy_key(id: &str) -> String {
    format!("copy-u-{id}")
}

/// The row under message `id`: Copy, and Go back and Branch where it has a place and nothing runs.
pub fn view(s: &Host, p: &Pal, id: &str) -> Option<El> {
    let body = said(s, id)?;
    let key = copy_key(id);
    let glyph = session_view::copied::glyph(s, &key, 14.0, p.icon_muted);
    let copy = user_menu_button(p, format!("prompt-copy-{id}"), words::copy_message(), false)
        .help(words::copy_message())
        .child(glyph)
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            tx.copy(body.clone());
            session_view::copied::mark_copied(s, key.clone(), tx);
        });
    let mut actions = row().gap(4.0).center_y().child(copy);
    if place(s, id).is_some() && !s.live && !s.prompts.busy {
        let (back, branch) = (id.to_owned(), id.to_owned());
        actions = actions
            .child(
                user_menu_button(
                    p,
                    format!("prompt-rewind-{id}"),
                    words::rewind_here(),
                    false,
                )
                .help(words::rewind_here())
                .child(icon(&icons::ROTATE_BACK, 14.0).color(p.icon_muted))
                .on_press_tx(move |s: &mut Host, tx: &mut Tx| rewind(s, &back, tx)),
            )
            .child(
                user_menu_button(p, format!("prompt-fork-{id}"), words::fork_here(), false)
                    .help(words::fork_here())
                    .child(icon(&icons::FORK, 14.0).color(p.icon_muted))
                    .on_press_tx(move |s: &mut Host, tx: &mut Tx| fork(s, &branch, tx)),
            );
    }
    Some(actions)
}

/// Moves whenever where the chat can be branched may have changed: its places read, a turn running or ending,
/// a branch on its way.
pub fn stamp(s: &Host) -> u64 {
    (s.prompts.version << 2) | (u64::from(s.live) << 1) | u64::from(s.prompts.busy)
}

/// What [`view`] shows for message `id` turns on, for the timeline to know when to build it again.
pub fn version(s: &Host, id: &str) -> u64 {
    let copied = session_view::copied::is_copied(s, &copy_key(id));
    (s.prompts.version << 3)
        | (u64::from(s.live) << 2)
        | (u64::from(s.prompts.busy) << 1)
        | u64::from(copied)
}

#[cfg(test)]
mod tests {
    use super::matched;

    fn shown(texts: &[(&str, &str)]) -> Vec<(String, String)> {
        texts
            .iter()
            .map(|(i, t)| ((*i).into(), (*t).into()))
            .collect()
    }

    #[test]
    fn messages_are_matched_to_their_places_by_their_words_in_order() {
        // codezal's list holds news the window shows apart, and the same words twice.
        let points = vec![
            (0, "merhaba".into()),
            (3, "[news] a command ended".into()),
            (5, "devam\net".into()),
            (9, "merhaba".into()),
        ];
        let places = matched(
            &shown(&[
                ("a", "merhaba"),
                ("b", "devam et"),
                ("c", "merhaba"),
                ("d", "yok"),
            ]),
            &points,
        );
        assert_eq!(places.get("a"), Some(&0));
        assert_eq!(places.get("b"), Some(&5));
        assert_eq!(places.get("c"), Some(&9));
        assert_eq!(places.get("d"), None);
    }

    #[test]
    fn a_message_with_no_match_keeps_the_rest_in_order() {
        let points = vec![(0, "bir".into()), (2, "iki".into())];
        let places = matched(
            &shown(&[("a", "sıfır"), ("b", "bir"), ("c", "iki")]),
            &points,
        );
        assert_eq!(
            (places.get("a"), places.get("b"), places.get("c")),
            (None, Some(&0), Some(&2))
        );
    }
}
