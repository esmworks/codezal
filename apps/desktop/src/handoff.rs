//! Moving a chat to another agent. A chat is the window's, and the agents' sessions are its parts: picking a model
//! of another agent (or of Codezal's own providers from another agent's chat) in a started chat goes on in a new
//! session of that agent. No agent can take over another's session, so the conversation so far goes with the next
//! message as text, ahead of what the person wrote, and the window shows it as it was rather than that text.
//!
//! The record keeps each chat's earlier sessions, so the list shows the chat once, under its title, and the
//! conversation so far is kept beside the record as the window showed it (words and the calls made, without their
//! output), so opening the chat again shows it without starting the agents it was had with.

use std::collections::HashMap;
use std::path::PathBuf;

use opencode_kit::model::{Assistant, Message, Notice, NoticeKind, Part as Shown, ToolStatus};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent::Ask;
use crate::fold::Fold;
use crate::host::Host;
use crate::record::Part;
use crate::words;

/// What the agent is sent ahead of the person's message, between these, and what a replay of it leaves out.
const OPEN: &str = "<codezal-handoff>";
const CLOSE: &str = "</codezal-handoff>";
/// The most of the conversation so far that goes with the message, in characters, the latest kept: about 12,000
/// tokens, enough to go on from without filling a small model's window.
const BUDGET: usize = 48_000;

/// A message of the conversation so far, as it is kept and sent on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum Kept {
    User {
        text: String,
    },
    Assistant {
        parts: Vec<KeptPart>,
    },
    Notice {
        text: String,
    },
    /// The chat went on with `agent`, by the name the list gives it.
    Moved {
        agent: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum KeptPart {
    Text {
        text: String,
    },
    Tool {
        name: String,
        title: String,
        input: Value,
    },
}

/// A chat on its way to another agent: its next message opens the new session.
pub struct Moving {
    /// The chat's sessions so far, oldest first.
    parts: Vec<Part>,
    title: Option<String>,
    kept: Vec<Kept>,
}

#[derive(Default)]
pub struct State {
    pub moving: Option<Moving>,
    /// The conversations so far read or written this run, by the session they lead to.
    kept: HashMap<String, Vec<Kept>>,
}

/// The conversation `messages` as it is kept: the person's words, the replies' words and calls, and the notices.
pub fn keep(messages: &[Message]) -> Vec<Kept> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::User { text, .. } => Some(Kept::User { text: text.clone() }),
            Message::Assistant(a) => {
                let parts: Vec<KeptPart> = a
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        Shown::Text { text } if !text.trim().is_empty() => {
                            Some(KeptPart::Text { text: text.clone() })
                        }
                        Shown::Tool {
                            name, title, input, ..
                        } => Some(KeptPart::Tool {
                            name: name.clone(),
                            title: title.clone(),
                            input: input.clone(),
                        }),
                        _ => None,
                    })
                    .collect();
                (!parts.is_empty()).then_some(Kept::Assistant { parts })
            }
            Message::Notice(Notice {
                kind: NoticeKind::Text(text),
                ..
            }) => Some(Kept::Notice { text: text.clone() }),
            Message::Notice(Notice {
                kind: NoticeKind::Agent { agent, .. },
                ..
            }) => Some(Kept::Moved {
                agent: agent.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// The kept conversation as the timeline shows it, its ids its own.
pub fn shown(kept: &[Kept]) -> Vec<Message> {
    kept.iter()
        .enumerate()
        .map(|(n, k)| {
            let id = format!("e{n:05}");
            match k {
                Kept::User { text } => Message::User {
                    id,
                    text: text.clone(),
                },
                Kept::Assistant { parts } => Message::Assistant(Assistant {
                    id: id.clone(),
                    parts: parts
                        .iter()
                        .map(|p| match p {
                            KeptPart::Text { text } => Shown::Text { text: text.clone() },
                            KeptPart::Tool { name, title, input } => Shown::Tool {
                                id: format!("{id}-{title}"),
                                name: name.clone(),
                                status: ToolStatus::Completed,
                                title: title.clone(),
                                input: input.clone(),
                                files: Vec::new(),
                                metadata: json!({}),
                            },
                        })
                        .collect(),
                    ..Default::default()
                }),
                Kept::Notice { text } => Message::Notice(Notice {
                    id,
                    kind: NoticeKind::Text(text.clone()),
                }),
                Kept::Moved { agent } => Message::Notice(Notice {
                    id,
                    kind: NoticeKind::Agent {
                        agent: agent.clone(),
                        previous: None,
                    },
                }),
            }
        })
        .collect()
}

/// The message to send: the conversation so far, the latest of it as much as fits, ahead of `text`.
pub fn wrapped(kept: &[Kept], text: &str) -> String {
    let lines: Vec<String> = kept
        .iter()
        .filter_map(|k| match k {
            Kept::User { text } => Some(format!("[User]\n{text}")),
            Kept::Assistant { parts } => Some(format!(
                "[Assistant]\n{}",
                parts
                    .iter()
                    .map(|p| match p {
                        KeptPart::Text { text } => text.clone(),
                        KeptPart::Tool { name, title, .. } => format!("({name}: {title})"),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            )),
            Kept::Notice { .. } | Kept::Moved { .. } => None,
        })
        .collect();
    let mut room = BUDGET;
    let mut from = lines.len();
    while from > 0 && lines[from - 1].len() < room {
        room -= lines[from - 1].len();
        from -= 1;
    }
    let left_out = if from > 0 {
        format!("({from} earlier messages left out)\n\n")
    } else {
        String::new()
    };
    format!(
        "{OPEN}\nThis conversation was begun with another agent. What was said so far follows, oldest first; it is \
         context to go on from, and the message after it is the one to answer.\n\n{left_out}{}\n{CLOSE}\n\n{text}",
        lines[from..].join("\n\n")
    )
}

/// The person's words in a message that may carry the conversation before it.
pub fn strip(text: &str) -> &str {
    match text
        .strip_prefix(OPEN)
        .and_then(|rest| rest.split_once(CLOSE))
    {
        Some((_, after)) => after.trim_start(),
        None => text,
    }
}

/// What the list calls agent `name`, Codezal's own for `None`.
fn agent_title(name: Option<&str>) -> String {
    let Some(name) = name else {
        return "Codezal".to_owned();
    };
    crate::agents::choices()
        .into_iter()
        .find(|c| c.name.as_deref() == Some(name))
        .map_or_else(|| name.to_owned(), |c| c.title)
}

/// Moves the chat shown to `agent` (Codezal's own for `None`) with model `value`, or one already on its way
/// elsewhere. Back to the agent it was on, it opens that chat again as it was.
pub fn start(s: &mut Host, agent: Option<String>, value: String) -> Result<(), String> {
    if let Some(name) = &agent {
        crate::agents::launch(name)?;
    }
    if s.handoff.moving.is_none() {
        let Some(from) = s.session.clone() else {
            return Ok(());
        };
        if s.live || s.opening {
            return Err(words::wait_for_turn().to_owned());
        }
        let mut parts = s.record.continued.get(&from).cloned().unwrap_or_default();
        parts.push(Part {
            session_id: from.clone(),
            agent: s.chat_agent.clone(),
        });
        let title = s
            .sessions
            .iter()
            .find(|v| v["sessionId"].as_str() == Some(from.as_str()))
            .and_then(|v| v["title"].as_str())
            .map(str::to_owned);
        let kept = keep(&s.fold.borrow().transcript.messages);
        s.leave();
        s.session = None;
        s.handoff.moving = Some(Moving { parts, title, kept });
    } else if let Some(last) = s.handoff.moving.as_ref().and_then(|m| m.parts.last())
        && last.agent == agent
    {
        let (id, cwd) = (last.session_id.clone(), s.cwd.clone());
        s.open_session(&id, &cwd);
        return Ok(());
    }
    s.chat_agent = agent;
    s.choices.stale = true;
    crate::choices::let_go_stale(s);
    s.ensure_agent();
    s.models.wanted = (!value.is_empty()).then_some(value);
    s.fold = std::cell::RefCell::new(fold(s, crate::host::DRAFT));
    Ok(())
}

/// The fold of session `id` as a new chat opens it: with the conversation so far when the chat is moving.
pub fn fold(s: &Host, id: &str) -> Fold {
    let mut f = Fold::new(id);
    if let Some(m) = &s.handoff.moving {
        let mut kept = m.kept.clone();
        kept.push(Kept::Moved {
            agent: agent_title(s.chat_agent.as_deref()),
        });
        f.transcript.messages = shown(&kept);
        f.earlier = kept.len();
    }
    f
}

/// The first message of a moving chat's new session `session`, which it becomes: the text sent with the
/// conversation so far, the chat kept as that session's from now on. Any other message is sent as it is.
pub fn wrap(s: &mut Host, session: &str, text: &str) -> String {
    let Some(m) = s.handoff.moving.take() else {
        return text.to_owned();
    };
    let agent = s.pool.agent_of(session).map(str::to_owned);
    let mut kept = m.kept;
    kept.push(Kept::Moved {
        agent: agent_title(agent.as_deref()),
    });
    let message = wrapped(&kept, text);
    let left = m.parts.last().map(|p| p.session_id.clone());
    s.handoff.kept.insert(session.to_owned(), kept.clone());
    if let Some(path) = file(s, session) {
        write(&path, &kept);
    }
    if let Some(path) = left.and_then(|id| file(s, &id)) {
        let _ = std::fs::remove_file(path);
    }
    let now = chrono::Utc::now().to_rfc3339();
    let cwd = s.cwd.clone();
    s.record.continue_chat(
        session,
        agent.as_deref(),
        &cwd,
        m.title.as_deref(),
        m.parts,
        &now,
    );
    // Codezal's own agent would name the session after the text it is sent: it keeps the chat's title.
    if agent.is_none()
        && let Some(title) = m.title
    {
        s.ask(Ask::Rename {
            session: session.to_owned(),
            cwd,
            title,
            open: true,
        });
    }
    s.keep_record();
    message
}

/// Puts the conversation before chat `id`'s session ahead of what its replay brings.
pub fn reopen(s: &mut Host, id: &str) {
    if !s.record.continued.contains_key(id) {
        return;
    }
    if !s.handoff.kept.contains_key(id) {
        let read = file(s, id)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Vec<Kept>>(&b).ok());
        match read {
            Some(kept) => {
                s.handoff.kept.insert(id.to_owned(), kept);
            }
            None => return,
        }
    }
    let kept = &s.handoff.kept[id];
    let mut f = s.fold.borrow_mut();
    f.transcript.messages = shown(kept);
    f.earlier = kept.len();
}

/// Chat `id` was deleted: its earlier sessions of Codezal's own go too, and what was kept of it.
pub fn forget(s: &mut Host, id: &str) {
    for p in s.record.continued.remove(id).unwrap_or_default() {
        if p.agent.is_none() {
            s.ask(Ask::Delete {
                session: p.session_id,
            });
        }
    }
    s.handoff.kept.remove(id);
    if let Some(path) = file(s, id) {
        let _ = std::fs::remove_file(path);
    }
}

fn file(s: &Host, id: &str) -> Option<PathBuf> {
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(s.kept_dir()?.join(format!("{safe}.json")))
}

fn write(path: &std::path::Path, kept: &[Kept]) {
    let done = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, serde_json::to_vec(kept).unwrap_or_default()));
    if let Err(e) = done {
        eprintln!("codezal-desktop: could not keep the conversation so far: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_conversation_so_far_goes_ahead_of_the_message_and_a_replay_shows_the_message_alone() {
        let kept = vec![
            Kept::User { text: "hi".into() },
            Kept::Assistant {
                parts: vec![
                    KeptPart::Text {
                        text: "hello".into(),
                    },
                    KeptPart::Tool {
                        name: "read".into(),
                        title: "README.md".into(),
                        input: json!({}),
                    },
                ],
            },
            Kept::Notice {
                text: "news".into(),
            },
            Kept::Moved {
                agent: "Gemini".into(),
            },
        ];
        let sent = wrapped(&kept, "go on");
        assert!(sent.contains("[User]\nhi") && sent.contains("hello\n(read: README.md)"));
        assert!(!sent.contains("news") && !sent.contains("Gemini") && sent.ends_with("\n\ngo on"));
        assert_eq!(strip(&sent), "go on");
        assert_eq!(strip("plain"), "plain");
        // Kept as shown, it reads back the same.
        assert_eq!(keep(&shown(&kept)), kept);
    }

    #[test]
    fn the_oldest_messages_are_left_out_past_the_budget() {
        let long = "x".repeat(BUDGET / 2);
        let kept: Vec<Kept> = (0..3).map(|_| Kept::User { text: long.clone() }).collect();
        let sent = wrapped(&kept, "go on");
        assert!(sent.contains("(2 earlier messages left out)"));
        assert!(sent.len() < BUDGET);
    }
}
