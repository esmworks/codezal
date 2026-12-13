//! The card of what runs in the background: the commands the turn left running and the subagents it started, each
//! with how long it has run or how many calls it made. A command the turn waits on is not here: the chat shows it
//! as it waits, and most end within a moment, so the card would come and go with each. The card shows only while
//! something runs.

use std::time::Duration;

use codezal_protocol::ToolCallStatus;
use rune::{El, Icon, Tx, col, icon, row, text};
use session_view::palette::Pal;

use super::{State, card, rule, style, title};
use crate::host::Host;
use crate::panel::Tab;
use crate::panel::background::Open;
use crate::{icons, words};

#[derive(Default)]
pub struct Work {
    /// The clock when the times were last drawn.
    beat: f64,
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

/// Keeps the times moving while a command runs in the background. True when the card is to be drawn again.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    // The card stands only beside a chat with the side panel closed; elsewhere there are no times to move.
    if s.panel.open || s.on_home() {
        return false;
    }
    if !s.panel.background.jobs.iter().any(|j| j.ended.is_none()) {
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
    use codezal_protocol::{SessionUpdate, ToolCall, ToolKind};
    use serde_json::json;

    /// However long the turn waits on a command, the chat shows it; the card is for what runs beside the turn.
    #[test]
    fn a_command_the_turn_waits_on_leaves_the_card_alone() {
        let mut s = Host::for_test("/p");
        s.live = true;
        s.fold.user("run the tests", 0);
        let u = SessionUpdate::ToolCall(ToolCall {
            tool_call_id: "a".into(),
            title: "cargo test".into(),
            kind: Some(ToolKind::Execute),
            status: Some(ToolCallStatus::InProgress),
            content: vec![],
            locations: vec![],
            raw_input: Some(json!({"command": "cargo test"})),
            raw_output: None,
            meta: None,
        });
        s.fold.apply(&u, 1);
        s.panel.background.note("s", &u);
        assert!(lines(&s).is_empty());
    }
}
