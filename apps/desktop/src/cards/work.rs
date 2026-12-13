//! The card of what runs now: the command the turn waits on, the commands it left in the background and the
//! subagents it started, each with how long it has run. A long command otherwise shows only as a waiting line at
//! the end of the chat; here it is named with its time, beside what else runs. The card shows only while something
//! runs.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use codezal_protocol::{SessionUpdate, ToolCall, ToolCallStatus, ToolKind};
use opencode_kit::model::{Message, Part, ToolStatus, Transcript};
use rune::{El, Icon, Tx, col, icon, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use super::{State, card, rule, style, title};
use crate::host::Host;
use crate::panel::Tab;
use crate::panel::background::Open;
use crate::{icons, words};

/// What makes a call a command the turn waits on, rather than one it leaves in the background or one a subagent
/// runs: those two have lines of their own.
fn waited_on(c: &ToolCall) -> bool {
    let behind = c
        .raw_input
        .as_ref()
        .and_then(|v| v.get("run_in_background"))
        .and_then(Value::as_bool)
        == Some(true);
    let child = c
        .meta
        .as_ref()
        .and_then(|m| m.pointer("/codezal/parentToolCallId"))
        .is_some();
    c.kind == Some(ToolKind::Execute) && !behind && !child
}

/// Marks a command running from now, unless it already runs.
fn start(run: &mut Run) {
    if !matches!(run, Run::Since(_)) {
        *run = Run::Since(Instant::now());
    }
}

/// Whether an update shows output of its call's terminal: the command it names runs.
fn shows_output(meta: Option<&Value>) -> bool {
    meta.is_some_and(|m| {
        m.get("terminal_output").is_some() || m.get("terminal_output_delta").is_some()
    })
}

/// How a command the turn waits on stands, as far as its running goes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Run {
    /// Told of, not running yet: an agent may tell of a call as the model begins to write it.
    Told,
    /// Waiting for leave to run.
    Asked,
    /// Running since then.
    Since(Instant),
}

#[derive(Default)]
pub struct Work {
    /// The commands the turn waits on, in every chat, by their call. The time is counted from when a command
    /// runs, not from when it was told of: writing it and waiting for leave are not running, and counting them
    /// would name a command that runs a moment. A chat left while one runs and opened again keeps its time.
    since: HashMap<String, Run>,
    /// The clock when the times were last drawn.
    beat: f64,
}

impl Work {
    /// Takes in one update of any chat: a command its turn starts, or how one it started stands.
    pub fn note(&mut self, update: &SessionUpdate) {
        match update {
            SessionUpdate::ToolCall(c) if waited_on(c) => {
                // An agent may tell of a call again as its input completes: its time runs from when it first ran.
                let run = self
                    .since
                    .entry(c.tool_call_id.clone())
                    .or_insert(Run::Told);
                if c.status == Some(ToolCallStatus::InProgress) && *run != Run::Asked {
                    start(run);
                }
            }
            SessionUpdate::ToolCallUpdate(u) => {
                if matches!(
                    u.status,
                    Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
                ) {
                    self.since.remove(&u.tool_call_id);
                    return;
                }
                let Some(run) = self.since.get_mut(&u.tool_call_id) else {
                    return;
                };
                // Saying it runs, or showing its output, is running whatever it waited for. Another agent (Claude
                // Code's) leaves a call pending until it is done and shows no output of a quiet command, so its
                // command runs once its input is complete: the update that completes it, unless leave is asked.
                let runs =
                    u.status == Some(ToolCallStatus::InProgress) || shows_output(u.meta.as_ref());
                if runs || (u.raw_input.is_some() && *run == Run::Told) {
                    start(run);
                }
            }
            _ => {}
        }
    }

    /// Leave is asked to run call `call`: it does not run until it is given.
    pub fn asked(&mut self, call: &str) {
        if let Some(run) = self.since.get_mut(call) {
            *run = Run::Asked;
        }
    }

    /// Leave to run call `call` was answered: given, it runs now; refused, it ends with its call.
    pub fn answered(&mut self, call: &str) {
        if let Some(run @ Run::Asked) = self.since.get_mut(call) {
            *run = Run::Since(Instant::now());
        }
    }

    /// The commands of the open chat's turn that run now, as its transcript has them: the call, the command and
    /// when it began to run. Another agent's (Claude Code's) stays pending in the transcript while it runs.
    fn shells<'a>(
        &'a self,
        t: &'a Transcript,
    ) -> impl Iterator<Item = (&'a str, &'a str, Instant)> {
        let replies = t.messages.iter().rev().filter_map(|m| match m {
            Message::Assistant(a) => Some(a),
            _ => None,
        });
        replies.take(4).flat_map(move |a| {
            a.parts.iter().filter_map(move |p| match p {
                Part::Tool {
                    id, title, status, ..
                } => {
                    let Run::Since(since) = *self.since.get(id)? else {
                        return None;
                    };
                    matches!(status, ToolStatus::Running | ToolStatus::Pending).then_some((
                        id.as_str(),
                        title.as_str(),
                        since,
                    ))
                }
                _ => None,
            })
        })
    }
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

/// How long a command the turn waits on runs before the card names it. Most end within a moment, and the card
/// would come and go with each of them; one that runs longer is the one worth seeing.
const LONG: f64 = 5.0;

/// Whether a command the turn waits on has run long enough to be named.
fn long(since: Instant) -> bool {
    since.elapsed().as_secs_f64() >= LONG
}

fn lines(s: &Host) -> Vec<Line> {
    let mut out = Vec::new();
    if s.live {
        let shells = s.cards.work.shells(&s.fold.transcript);
        for (call, command, since) in shells.filter(|x| long(x.2)) {
            out.push(Line {
                key: format!("work-shell-{call}"),
                glyph: &icons::TERMINAL,
                said: crate::panel::shell::first_line(command),
                mono: true,
                meta: words::duration(since.elapsed().as_secs_f64()),
                open: Some(Open::Shell(call.to_owned())),
            });
        }
    }
    let b = &s.panel.background;
    // The agent counts a command's time when asked; between askings it runs on.
    let since_listed = b.listed.map_or(0.0, |t| t.elapsed().as_secs_f64());
    for j in b.jobs.iter().filter(|j| j.ended.is_none()) {
        out.push(Line {
            key: format!("work-job-{}", j.id),
            glyph: &icons::TERMINAL,
            said: crate::panel::shell::first_line(&j.command),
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

/// Forgets the commands once no turn runs, and keeps the times moving while something runs. True when the
/// card is to be drawn again.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    // A turn stopped or failed leaves its commands without an end of their own; once no chat runs, none runs.
    if !s.live && !crate::away::any(s) {
        s.cards.work.since.clear();
    }
    // The card stands only beside a chat with the side panel closed; elsewhere there are no times to move.
    if s.panel.open || s.on_home() {
        return false;
    }
    let runs = (s.live && s.cards.work.shells(&s.fold.transcript).next().is_some())
        || s.panel.background.jobs.iter().any(|j| j.ended.is_none());
    if !runs {
        return false;
    }
    let w = &mut s.cards.work;
    let due = s.clock - w.beat >= 1.0;
    if due {
        w.beat = s.clock;
    }
    // Wake when the next second is up, not a second from any frame, so no second is skipped.
    let left = (w.beat + 1.0 - s.clock).max(0.05);
    tx.wake_after(Duration::from_secs_f64(left));
    due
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
    use codezal_protocol::ToolCallUpdate;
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
        w.since
            .iter()
            .filter(|x| matches!(x.1, Run::Since(_)))
            .map(|x| x.0.as_str())
            .collect()
    }

    #[test]
    fn a_command_counts_from_when_it_runs_until_it_ends() {
        let mut w = Work::default();
        w.note(&call("a", json!({"command": "cargo test"}), None));
        assert!(running(&w).is_empty(), "waiting for leave is not running");
        w.note(&status("a", ToolCallStatus::InProgress));
        assert_eq!(running(&w), ["a"]);
        w.note(&status("a", ToolCallStatus::Completed));
        assert!(w.since.is_empty());
    }

    #[test]
    fn background_and_subagent_commands_are_left_to_their_own_lines() {
        let mut w = Work::default();
        w.note(&call(
            "bg",
            json!({"command": "x", "run_in_background": true}),
            None,
        ));
        w.note(&call(
            "child",
            json!({"command": "x"}),
            Some(json!({"codezal": {"parentToolCallId": "sub1"}})),
        ));
        assert!(w.since.is_empty());
    }

    #[test]
    fn a_running_command_is_read_from_the_open_chat() {
        let mut fold = crate::fold::Fold::new("s");
        fold.user("run the tests", 0);
        let mut w = Work::default();
        for u in [
            call("a", json!({"command": "cargo test"}), None),
            status("a", ToolCallStatus::InProgress),
        ] {
            fold.apply(&u, 1);
            w.note(&u);
        }
        let shells: Vec<_> = w
            .shells(&fold.transcript)
            .map(|(id, cmd, _)| (id, cmd))
            .collect();
        assert_eq!(shells, [("a", "cargo test")]);
        let done = status("a", ToolCallStatus::Completed);
        fold.apply(&done, 2);
        w.note(&done);
        assert_eq!(w.shells(&fold.transcript).count(), 0);
    }

    #[test]
    fn a_short_command_leaves_the_card_alone() {
        let mut s = Host::for_test("/p");
        s.live = true;
        s.fold.user("run the tests", 0);
        for u in [
            call("a", json!({"command": "cargo test"}), None),
            status("a", ToolCallStatus::InProgress),
        ] {
            s.fold.apply(&u, 1);
            s.cards.work.note(&u);
        }
        assert!(lines(&s).is_empty(), "most commands end within a moment");
        let before = Instant::now() - std::time::Duration::from_secs_f64(LONG + 1.0);
        s.cards.work.since.insert("a".into(), Run::Since(before));
        assert_eq!(lines(&s).len(), 1);
    }

    #[test]
    fn a_call_told_of_again_keeps_the_time_it_began_to_run() {
        let mut w = Work::default();
        w.note(&call("a", json!({}), None));
        w.note(&status("a", ToolCallStatus::InProgress));
        let first = w.since["a"];
        std::thread::sleep(std::time::Duration::from_millis(5));
        w.note(&call("a", json!({"command": "cargo test"}), None));
        w.note(&status("a", ToolCallStatus::InProgress));
        assert_eq!(w.since["a"], first);
    }

    /// Claude Code's adapter tells of a call as the model begins to write it and leaves it pending until it is
    /// done; that it runs comes as a beat of its progress or as output of its terminal.
    #[test]
    fn another_agents_command_runs_from_its_first_beat_or_output() {
        let mut fold = crate::fold::Fold::new("s");
        fold.user("run the tests", 0);
        let mut w = Work::default();
        let u = call("a", json!({"command": "cargo test"}), None);
        fold.apply(&u, 1);
        w.note(&u);
        assert_eq!(
            w.shells(&fold.transcript).count(),
            0,
            "a call being written or waiting for leave does not run"
        );
        let output = SessionUpdate::ToolCallUpdate(ToolCallUpdate {
            tool_call_id: "a".into(),
            meta: Some(json!({"terminal_output": {"terminal_id": "a", "data": "Compiling"}})),
            ..Default::default()
        });
        fold.apply(&output, 2);
        w.note(&output);
        assert_eq!(w.shells(&fold.transcript).count(), 1);

        let mut w = Work::default();
        w.note(&u);
        w.note(&status("a", ToolCallStatus::InProgress));
        assert_eq!(running(&w), ["a"]);
    }

    fn completed_input(id: &str) -> SessionUpdate {
        SessionUpdate::ToolCallUpdate(ToolCallUpdate {
            tool_call_id: id.into(),
            raw_input: Some(json!({"command": "sleep 8"})),
            ..Default::default()
        })
    }

    /// As Claude Code's adapter tells of a quiet command that waits for leave: the call as the model begins to
    /// write it, its complete input, the ask, and after the answer nothing until the call is done.
    #[test]
    fn a_command_waiting_for_leave_runs_from_the_answer() {
        let mut w = Work::default();
        w.note(&call("a", json!({}), None));
        assert_eq!(w.since["a"], Run::Told);
        w.note(&completed_input("a"));
        assert_eq!(
            running(&w),
            ["a"],
            "with no ask it runs once its input is complete"
        );

        let mut w = Work::default();
        w.note(&call("a", json!({}), None));
        w.asked("a");
        w.note(&completed_input("a"));
        assert!(running(&w).is_empty(), "waiting for leave is not running");
        w.answered("a");
        assert_eq!(running(&w), ["a"]);
    }
}
