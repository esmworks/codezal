//! The side chat: a panel over the chat's bottom right corner to ask about the conversation without touching it or
//! waiting for its turn. Codezal's agent copies the chat into a session of its own (`_codezal/session/side`) that
//! only reads, and leaves it out of the list. The panel shows only what is said in it; the chat it copied is on
//! the left already. Closing the panel keeps the side chat for when it is opened again; "Open as a chat" makes it
//! a chat of its own.
//!
//! What the side session sends is taken here before the window sees it, so it never touches the chat shown, its
//! notifications or the chats left running. It asks about nothing: a call that would need the person is refused.

use std::collections::HashMap;

use codezal_protocol::{
    PermissionOutcome, QuestionResponse, RequestPermissionResponse, SessionUpdate,
};
use rune::{El, TextEdit, Tx, col, el, icon, row, text, text_input};
use serde_json::Value;
use session_view::palette::Pal;

use crate::agent::{Ask, Incoming};
use crate::fold::Ended;
use crate::host::Host;
use crate::icons;
use crate::settings::view::style;
use crate::words;

/// What was said in a side chat, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Asked(String),
    Answer(String),
    /// A tool the model used, by its title.
    Tool(String),
}

#[derive(Default)]
pub struct Side {
    /// The side session, once the agent has started it.
    pub id: Option<String>,
    /// Opened in the agent, its copied history told: what comes after is the panel's.
    ready: bool,
    pub open: bool,
    pub live: bool,
    pub said: Vec<Said>,
    pub error: Option<String>,
    /// A question typed before the side session was ready.
    waiting: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// By the chat they were started from.
    pub chats: HashMap<String, Side>,
    pub edit: TextEdit,
}

impl State {
    fn parent_of(&self, side: &str) -> Option<String> {
        self.chats
            .iter()
            .find(|(_, c)| c.id.as_deref() == Some(side))
            .map(|(p, _)| p.clone())
    }
}

/// Opens the panel of the chat shown, starting its side chat when it has none; `quote` goes into the question.
pub fn open(s: &mut Host, quote: Option<&str>) {
    if s.foreign() {
        return;
    }
    let Some(parent) = s.session.clone() else {
        return;
    };
    if let Some(q) = quote {
        let quoted: String = q.lines().map(|l| format!("> {l}\n")).collect();
        s.side.edit = TextEdit::new(format!("{quoted}\n"));
    }
    let side = s.side.chats.entry(parent.clone()).or_default();
    side.open = true;
    side.error = None;
    if side.id.is_none() {
        s.ask(Ask::Side { session: parent });
    }
}

fn close(s: &mut Host) {
    if let Some(side) = s.session.clone().and_then(|p| s.side.chats.get_mut(&p)) {
        side.open = false;
    }
}

/// The agent started the side chat of `parent`: it is opened, which tells its copied history first.
pub fn started(s: &mut Host, parent: String, result: Result<String, String>) {
    let cwd = s.cwd.clone();
    let Some(side) = s.side.chats.get_mut(&parent) else {
        return;
    };
    match result {
        Ok(id) => {
            side.id = Some(id.clone());
            s.ask(Ask::Load { session: id, cwd });
        }
        Err(e) => {
            side.error = Some(e);
            side.waiting = None;
        }
    }
}

fn send(s: &mut Host) {
    let question = s.side.edit.text.trim().to_owned();
    let Some(parent) = s.session.clone() else {
        return;
    };
    let Some(side) = s.side.chats.get_mut(&parent) else {
        return;
    };
    if question.is_empty() || side.live {
        return;
    }
    s.side.edit = TextEdit::new("");
    side.error = None;
    side.said.push(Said::Asked(question.clone()));
    side.live = true;
    match (&side.id, side.ready) {
        (Some(id), true) => {
            let id = id.clone();
            s.ask(Ask::Prompt {
                session: id,
                text: question,
                images: Vec::new(),
                cwd: None,
            });
        }
        _ => side.waiting = Some(question),
    }
}

fn stop(s: &mut Host) {
    let id = s
        .session
        .as_ref()
        .and_then(|p| s.side.chats.get(p))
        .and_then(|c| c.id.clone());
    if let Some(id) = id {
        s.ask(Ask::Cancel { session: id });
    }
}

/// Makes the side chat a chat of its own and opens it.
fn promote(s: &mut Host) {
    let Some(parent) = s.session.clone() else {
        return;
    };
    let Some(id) = s.side.chats.get(&parent).and_then(|c| c.id.clone()) else {
        return;
    };
    let title = s
        .fold
        .title
        .clone()
        .or_else(|| crate::sidebar::title(s, &parent))
        .unwrap_or_else(|| words::new_chat().to_owned());
    s.side.chats.remove(&parent);
    s.ask(Ask::Promote {
        session: id,
        cwd: s.cwd.clone(),
        title: format!("{title} ({})", words::side_chat().to_lowercase()),
    });
}

/// What the agent sent, unless it is the side chat's: that is taken here and `None` given back.
pub fn intercept(s: &mut Host, m: Incoming) -> Option<Incoming> {
    let parent = |s: &Host, id: &str| s.side.parent_of(id);
    match m {
        Incoming::Update(n) => match parent(s, &n.session_id) {
            Some(p) => {
                if let Some(side) = s.side.chats.get_mut(&p)
                    && side.ready
                {
                    told(side, &n.update);
                }
                None
            }
            None => Some(Incoming::Update(n)),
        },
        Incoming::Opened {
            session,
            cwd,
            state,
        } => match parent(s, &session) {
            Some(p) => {
                let waiting = s.side.chats.get_mut(&p).and_then(|side| {
                    side.ready = true;
                    side.waiting.take()
                });
                if let Some(text) = waiting {
                    s.ask(Ask::Prompt {
                        session,
                        text,
                        images: Vec::new(),
                        cwd: None,
                    });
                }
                None
            }
            None => Some(Incoming::Opened {
                session,
                cwd,
                state,
            }),
        },
        Incoming::Ended {
            session,
            how,
            usage,
            found,
        } => match parent(s, &session) {
            Some(p) => {
                if let Some(side) = s.side.chats.get_mut(&p) {
                    side.live = false;
                    if let Ended::Failed(e) = how {
                        side.error = Some(e);
                    }
                }
                None
            }
            None => Some(Incoming::Ended {
                session,
                how,
                usage,
                found,
            }),
        },
        Incoming::Permission { request, reply } => {
            if parent(s, &request.session_id).is_none() {
                return Some(Incoming::Permission { request, reply });
            }
            let outcome = request
                .options
                .iter()
                .find(|o| o.kind.starts_with("reject"))
                .map(|o| PermissionOutcome::Selected {
                    option_id: o.option_id.clone(),
                })
                .unwrap_or(PermissionOutcome::Cancelled);
            let _ = reply.send(RequestPermissionResponse::from(outcome));
            None
        }
        Incoming::Question { request, reply } => {
            if parent(s, &request.session_id).is_none() {
                return Some(Incoming::Question { request, reply });
            }
            let _ = reply.send(QuestionResponse::Cancelled);
            None
        }
        other => Some(other),
    }
}

/// Adds what an update of the side session says to what was said in it.
fn told(side: &mut Side, update: &SessionUpdate) {
    match update {
        SessionUpdate::AgentMessageChunk { content, .. } => {
            let piece = serde_json::to_value(content)
                .ok()
                .and_then(|v| v.get("text").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default();
            match side.said.last_mut() {
                Some(Said::Answer(t)) => t.push_str(&piece),
                _ => side.said.push(Said::Answer(piece)),
            }
        }
        SessionUpdate::ToolCall(call) => side.said.push(Said::Tool(call.title.clone())),
        _ => {}
    }
}

/// The panel, while the chat shown has its side chat open.
pub fn panel(s: &Host, p: &Pal, window_h: f32) -> Option<El> {
    if s.on_home() {
        return None;
    }
    let side = s.side.chats.get(s.session.as_ref()?)?;
    if !side.open {
        return None;
    }
    let head = row()
        .w_full()
        .pl(14.0)
        .pr(6.0)
        .py(6.0)
        .gap(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(words::side_chat().to_owned())
                        .font(style(13.0, 600.0))
                        .color(p.text),
                )
                .child(
                    text(words::side_read_only().to_owned())
                        .font(style(11.5, 400.0))
                        .color(p.faint)
                        .truncate(),
                ),
        )
        .child(
            head_button(p, "side-promote", &icons::EXPAND, words::side_promote()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    promote(s);
                    tx.instant();
                },
            ),
        )
        .child(
            head_button(p, "side-close", &icons::X, words::close()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    close(s);
                    tx.instant();
                },
            ),
        );
    let mut body: Vec<El> = Vec::new();
    for (i, said) in side.said.iter().enumerate() {
        body.push(match said {
            Said::Asked(q) => row()
                .key(format!("side-asked-{i}"))
                .w_full()
                .child(el().grow(1.0))
                .child(
                    text(q.clone())
                        .font(style(13.0, 400.0))
                        .color(p.text)
                        .wrap()
                        .max_w(300.0)
                        .px(10.0)
                        .py(6.0)
                        .radius(10.0)
                        .fill(p.bg_base),
                ),
            Said::Answer(a) => el().key(format!("side-answer-{i}")).w_full().child(
                rune_kit::markdown::Markdown::new(a.clone())
                    .selectable(true)
                    .build(session_view::palette::kit(p)),
            ),
            Said::Tool(t) => text(format!("· {t}"))
                .key(format!("side-tool-{i}"))
                .font(style(12.0, 400.0))
                .color(p.faint)
                .truncate(),
        });
    }
    if side.said.is_empty() {
        body.push(
            text(words::side_empty().to_owned())
                .font(style(12.5, 400.0))
                .color(p.faint)
                .wrap()
                .w_full(),
        );
    }
    if side.live {
        body.push(
            text(words::side_thinking().to_owned())
                .font(style(12.0, 400.0))
                .color(p.faint),
        );
    }
    if let Some(e) = &side.error {
        body.push(
            text(e.clone())
                .font(style(12.0, 400.0))
                .color(p.danger)
                .wrap()
                .w_full(),
        );
    }
    let live = side.live;
    let input = text_input(&s.side.edit, style(13.0, 400.0))
        .key("side-input")
        .label(words::side_chat().to_owned())
        .placeholder(words::side_placeholder().to_owned(), p.faint)
        .color(p.text)
        .on_edit(|s: &mut Host| &mut s.side.edit)
        .on_submit(|s: &mut Host, tx: &mut Tx| {
            send(s);
            tx.instant();
        })
        .on_escape(move |s: &mut Host, tx: &mut Tx| {
            if live {
                stop(s);
            } else {
                close(s);
            }
            tx.instant();
        })
        .grow(1.0)
        .min_w(0.0);
    let foot = row().w_full().px(10.0).pb(10.0).child(
        row()
            .w_full()
            .min_h(36.0)
            .px(11.0)
            .py(6.0)
            .radius(10.0)
            .center_y()
            .fill(p.bg_base)
            .border(1.0, p.border)
            .child(input),
    );
    let h = (window_h - 120.0).clamp(240.0, 560.0);
    Some(
        el().pin(None, None, Some(18.0), Some(14.0)).child(
            col()
                .key("side")
                .w(400.0)
                .h(h)
                .radius(14.0)
                .fill(p.layer2)
                .border(1.0, p.border)
                .shadow(4.0, 18.0, p.shadow)
                .clip_rounded(14.0)
                .child(head)
                .child(
                    el().key("side-scroll")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(rune::ScrollSpec { stick_bottom: true })
                        .child(
                            col()
                                .w_full()
                                .self_start()
                                .px(14.0)
                                .py(12.0)
                                .gap(10.0)
                                .children(body),
                        ),
                )
                .child(foot),
        ),
    )
}

pub(crate) fn head_button(p: &Pal, key: &str, glyph: &'static rune::Icon, label: &str) -> El {
    el().key(key)
        .size(26.0, 26.0)
        .center()
        .radius(6.0)
        .hover(p.hover)
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .child(icon(glyph, 14.0).color(p.muted))
}

/// The head bar's way into the side chat of the chat shown.
pub fn button(s: &Host, p: &Pal) -> Option<El> {
    if s.foreign() || s.session.is_none() {
        return None;
    }
    Some(
        head_button(p, "side-open", &icons::MESSAGE, words::side_open()).on_press_tx(
            |s: &mut Host, tx: &mut Tx| {
                open(s, None);
                tx.instant();
            },
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use codezal_protocol::{ContentBlock, SessionNotification};

    fn update(session: &str, update: SessionUpdate) -> Incoming {
        Incoming::Update(SessionNotification {
            session_id: session.into(),
            update,
        })
    }

    #[test]
    fn the_side_sessions_words_go_to_the_panel_and_nothing_else_does() {
        let mut s = Host::for_test("/tmp");
        s.side.chats.insert(
            "main".into(),
            Side {
                id: Some("side".into()),
                ..Default::default()
            },
        );
        let chunk = |t: &str| SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text(t.to_owned()),
            message_id: None,
            meta: None,
        };
        // Its copied history, told as it opens, is not the panel's.
        assert!(intercept(&mut s, update("side", chunk("old"))).is_none());
        assert!(
            intercept(
                &mut s,
                Incoming::Opened {
                    session: "side".into(),
                    cwd: "/tmp".into(),
                    state: Value::Null
                }
            )
            .is_none()
        );
        assert!(intercept(&mut s, update("side", chunk("Pel"))).is_none());
        assert!(intercept(&mut s, update("side", chunk("ican"))).is_none());
        assert!(intercept(&mut s, update("main", chunk("x"))).is_some());
        let side = s.side.chats.get("main").unwrap();
        assert_eq!(side.said, vec![Said::Answer("Pelican".into())]);
        let ended = Incoming::Ended {
            session: "side".into(),
            how: Ended::Failed("no".into()),
            usage: None,
            found: Vec::new(),
        };
        assert!(intercept(&mut s, ended).is_none());
        assert_eq!(
            s.side.chats.get("main").unwrap().error.as_deref(),
            Some("no")
        );
    }
}
