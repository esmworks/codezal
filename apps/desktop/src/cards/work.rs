//! The card of what runs now: the command the turn waits on, the commands it left in the background and the
//! subagents it started, each with how long it has run. A long command otherwise shows only as a waiting line at
//! the end of the chat; here it is named with its time, beside what else runs. The card shows only while something
//! runs.

use std::time::{Duration, Instant};

use codezal_protocol::{SessionUpdate, ToolCallStatus, ToolKind};
use rune::{El, Icon, Tx, col, icon, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use super::{State, card, rule, style, title};
use crate::host::Host;
use crate::panel::Tab;
use crate::panel::background::Open;
use crate::{icons, words};

/// A command the turn runs and waits on.
struct Shell {
    call: String,
    command: String,
    /// When it began to run; none while it waits for leave to run.
    since: Option<Instant>,
}

#[derive(Default)]
pub struct Work {
    session: Option<String>,
    shells: Vec<Shell>,
    /// The clock when the times were last drawn.
    beat: f64,
}

impl Work {
    /// Takes in one update of the open session: a command the turn starts, or how one it started stands.
    pub fn note(&mut self, session: &str, update: &SessionUpdate) {
        if self.session.as_deref() != Some(session) {
            *self = Work {
                session: Some(session.to_owned()),
                ..Work::default()
            };
        }
        match update {
            SessionUpdate::ToolCall(c) => {
                if c.kind != Some(ToolKind::Execute)
                    || behind(c.raw_input.as_ref())
                    || c.meta
                        .as_ref()
                        .and_then(|m| m.pointer("/codezal/parentToolCallId"))
                        .is_some()
                {
                    return;
                }
                self.shells.retain(|x| x.call != c.tool_call_id);
                self.shells.push(Shell {
                    call: c.tool_call_id.clone(),
                    command: c.title.clone(),
                    since: (c.status == Some(ToolCallStatus::InProgress)).then(Instant::now),
                });
            }
            SessionUpdate::ToolCallUpdate(u) => {
                if matches!(
                    u.status,
                    Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
                ) {
                    self.shells.retain(|x| x.call != u.tool_call_id);
                    return;
                }
                let Some(sh) = self.shells.iter_mut().find(|x| x.call == u.tool_call_id) else {
                    return;
                };
                if u.status == Some(ToolCallStatus::InProgress) && sh.since.is_none() {
                    sh.since = Some(Instant::now());
                }
                if let Some(t) = u.title.as_ref().filter(|t| !t.is_empty()) {
                    sh.command = t.clone();
                }
            }
            _ => {}
        }
    }
}

/// Whether a `bash` call asks to run in the background: it is listed as a job once it starts.
fn behind(input: Option<&Value>) -> bool {
    input
        .and_then(|v| v.get("run_in_background"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// One line of the card.
struct Line {
    key: String,
    glyph: &'static Icon,
    said: String,
    mono: bool,
    meta: String,
    open: Option<Open>,
}

fn lines(s: &Host) -> Vec<Line> {
    let mut out = Vec::new();
    if s.live && s.cards.work.session == s.session {
        for sh in &s.cards.work.shells {
            if let Some(since) = sh.since {
                out.push(Line {
                    key: format!("work-shell-{}", sh.call),
                    glyph: &icons::TERMINAL,
                    said: sh.command.clone(),
                    mono: true,
                    meta: words::duration(since.elapsed().as_secs_f64()),
                    open: None,
                });
            }
        }
    }
    let b = &s.panel.background;
    // The agent counts a command's time when asked; between askings it runs on.
    let since_listed = b.listed.map_or(0.0, |t| t.elapsed().as_secs_f64());
    for j in b.jobs.iter().filter(|j| j.ended.is_none()) {
        out.push(Line {
            key: format!("work-job-{}", j.id),
            glyph: &icons::TERMINAL,
            said: j.command.clone(),
            mono: true,
            meta: words::duration(j.seconds + since_listed),
            open: Some(Open::Job(j.id.clone())),
        });
    }
    for sub in b.subs.iter().rev().filter(|x| {
        matches!(
            x.status,
            ToolCallStatus::Pending | ToolCallStatus::InProgress
        )
    }) {
        out.push(Line {
            key: format!("work-sub-{}", sub.call),
            glyph: &icons::BOT,
            said: sub.title.clone(),
            mono: false,
            meta: words::calls(sub.calls.len()),
            open: Some(Open::Sub(sub.call.clone())),
        });
    }
    out
}

/// Forgets the commands of a turn that ended, and keeps the times moving while something runs. True when the
/// card is to be drawn again.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    if !s.live || s.cards.work.session != s.session {
        s.cards.work.shells.clear();
    }
    // The card stands only beside a chat with the side panel closed; elsewhere there are no times to move.
    if s.panel.open || s.on_home() {
        return false;
    }
    let runs = s.cards.work.shells.iter().any(|x| x.since.is_some())
        || s.panel.background.jobs.iter().any(|j| j.ended.is_none());
    if !runs {
        return false;
    }
    tx.wake_after(Duration::from_secs(1));
    let w = &mut s.cards.work;
    if s.clock - w.beat >= 1.0 {
        w.beat = s.clock;
        return true;
    }
    false
}

pub fn view(s: &Host, p: &Pal) -> Option<El> {
    let lines = lines(s);
    if lines.is_empty() {
        return None;
    }
    let head = vec![
        title(p, words::tab_background()),
        text(lines.len().to_string())
            .font(style(14.0, 400.0))
            .color(p.faint),
    ];
    let mut body = Vec::new();
    if !s.cards.work_shut {
        body.push(rule(p));
        let mut list = col().w_full().py(6.0);
        for l in lines {
            list = list.child(line(p, l));
        }
        body.push(list);
    }
    Some(card(
        p,
        "work",
        head,
        None,
        s.cards.work_shut,
        |c: &mut State| c.work_shut = !c.work_shut,
        body,
    ))
}

fn line(p: &Pal, l: Line) -> El {
    let font = if l.mono {
        style(13.0, 400.0).mono()
    } else {
        style(14.0, 400.0)
    };
    let mut r = row()
        .key(l.key)
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .label(l.said.clone())
        .child(icon(l.glyph, 15.0).color(p.muted))
        .child(
            text(l.said)
                .font(font)
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(text(l.meta).font(style(13.0, 400.0)).color(p.faint));
    if let Some(open) = l.open {
        r = r
            .hover(p.hover)
            .role("button")
            .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                s.panel.background.open = Some(open.clone());
                s.panel.background.ask_now();
                let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
                s.panel.show(Tab::Background, &cwd, wake.as_ref());
                tx.instant();
            });
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use codezal_protocol::{ToolCall, ToolCallUpdate};
    use serde_json::json;

    fn call(id: &str, input: Value, meta: Option<Value>) -> SessionUpdate {
        SessionUpdate::ToolCall(ToolCall {
            tool_call_id: id.into(),
            title: "cargo test".into(),
            kind: Some(ToolKind::Execute),
            status: Some(ToolCallStatus::Pending),
            content: vec![],
            locations: vec![],
            raw_input: Some(input),
            raw_output: None,
            meta,
        })
    }

    fn status(id: &str, st: ToolCallStatus) -> SessionUpdate {
        SessionUpdate::ToolCallUpdate(ToolCallUpdate {
            tool_call_id: id.into(),
            status: Some(st),
            ..Default::default()
        })
    }

    fn running(w: &Work) -> Vec<&str> {
        w.shells
            .iter()
            .filter(|x| x.since.is_some())
            .map(|x| x.call.as_str())
            .collect()
    }

    #[test]
    fn a_command_counts_from_when_it_runs_until_it_ends() {
        let mut w = Work::default();
        w.note("s", &call("a", json!({"command": "cargo test"}), None));
        assert!(running(&w).is_empty(), "waiting for leave is not running");
        w.note("s", &status("a", ToolCallStatus::InProgress));
        assert_eq!(running(&w), ["a"]);
        w.note("s", &status("a", ToolCallStatus::Completed));
        assert!(w.shells.is_empty());
    }

    #[test]
    fn background_and_subagent_commands_are_left_to_their_own_lines() {
        let mut w = Work::default();
        w.note(
            "s",
            &call(
                "bg",
                json!({"command": "x", "run_in_background": true}),
                None,
            ),
        );
        w.note(
            "s",
            &call(
                "child",
                json!({"command": "x"}),
                Some(json!({"codezal": {"parentToolCallId": "sub1"}})),
            ),
        );
        assert!(w.shells.is_empty());
    }

    #[test]
    fn another_session_starts_afresh() {
        let mut w = Work::default();
        w.note("s", &call("a", json!({"command": "x"}), None));
        w.note("t", &status("a", ToolCallStatus::InProgress));
        assert!(w.shells.is_empty());
    }
}
