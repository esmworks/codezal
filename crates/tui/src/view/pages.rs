//! The pages opened over the transcript: a subagent's work and a background command's output.

use std::collections::HashMap;

use codezal_protocol::ToolCallStatus;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::cut_line;
use super::transcript::{draw_transcript, held, hold, settle_scroll, window};
use crate::app::{App, Entry};
use crate::markdown::clean;
use crate::theme::{current as theme, fg};

/// A subagent's work in `area`: a heading row with its name and task, then its transcript, scrolled as the main
/// one is. Returns the rows scrolled up from the bottom and, for the scrollbar, where its text is and its rows.
pub(super) fn draw_subagent(
    buf: &mut Buffer,
    area: Rect,
    app: &App,
    v: &crate::app::SubView,
) -> (usize, Option<(Rect, usize)>) {
    let dim = fg(theme().dim);
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let title = clean(&v.title);
    let mut spans = vec![Span::styled(
        title,
        Style::default().add_modifier(Modifier::BOLD),
    )];
    // Where it is among the session's subagents, which ← and → go through.
    let calls: Vec<&str> = app
        .entries
        .iter()
        .filter_map(|e| match e {
            Entry::Tool {
                id, subagent: true, ..
            } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    if let (Some(at), n @ 2..) = (calls.iter().position(|c| *c == v.call), calls.len()) {
        spans.push(Span::styled(format!(" · {} of {n}", at + 1), dim));
    }
    spans.push(Span::styled(" · ↑ back", dim));
    if let Some(n) = &v.note {
        if !v.entries.is_empty() {
            spans.push(Span::styled(format!(" · {n}"), dim));
        }
    }
    Paragraph::new(cut_line(spans, head.width as usize)).render(head, buf);
    if v.entries.is_empty() {
        let note = v.note.as_deref().unwrap_or_default();
        Paragraph::new(Line::styled(note.to_string(), dim)).render(body, buf);
        return (0, None);
    }
    let mut cache = app.sub_cache.borrow_mut();
    cache.thoughts = app.show_thoughts;
    cache.live = app.entries.iter().any(|e| {
        matches!(e, Entry::Tool { id, status: ToolCallStatus::Pending | ToolCallStatus::InProgress, .. }
            if *id == v.call)
    });
    // A subagent's work is what this view is opened to see, so it is not folded.
    let rows = cache.update(
        &v.entries,
        body.width,
        app.expand_tools,
        &app.open,
        None,
        &HashMap::new(),
    );
    let total: usize = rows.iter().sum();
    let before = app.sub_rows.replace(total);
    let height = body.height as usize;
    // A click is placed by its row in the whole area, which starts with the heading.
    let heading = (body.y - area.y) as usize;
    let up = match held(app, &cache) {
        Some((at, row)) => hold(total, at, row.saturating_sub(heading), height),
        None => settle_scroll(app.sub_scroll.get(), before, total, height),
    };
    app.sub_scroll.set(up);
    let (first, skip) = window(&rows, height, up);
    draw_transcript(buf, body, &cache.drawn, first, skip);
    let mut targets = vec![None; heading];
    targets.extend(cache.targets(first, skip, height));
    *app.targets.borrow_mut() = targets;
    (up, Some((body, total)))
}

/// A background command's output in `area`: a heading row with its id, command and how it stands, then the
/// output's last lines, scrolled as the transcript is. Returns the rows scrolled up from the bottom.
pub(super) fn draw_job(buf: &mut Buffer, area: Rect, app: &App, v: &crate::jobs::JobView) -> usize {
    let dim = fg(theme().dim);
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let job = app.jobs.iter().find(|j| j.id == v.id);
    let mut spans = vec![Span::styled(
        v.id.clone(),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if let Some(j) = job {
        spans.push(Span::raw(format!(
            " {}",
            clean(&crate::jobs::first_line(&j.command))
        )));
        spans.push(Span::styled(format!(" · {}", crate::jobs::state(j)), dim));
    }
    spans.push(Span::styled(" · ↑ back", dim));
    Paragraph::new(cut_line(spans, head.width as usize)).render(head, buf);
    if v.lines.is_empty() {
        let note = v.note.as_deref().unwrap_or_default();
        Paragraph::new(Line::styled(note.to_string(), dim)).render(body, buf);
        return 0;
    }
    let lines: Vec<Line> = v.lines.iter().map(|l| Line::raw(l.as_str())).collect();
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = text.line_count(body.width);
    let height = body.height as usize;
    let before = app.sub_rows.replace(total);
    let up = settle_scroll(app.sub_scroll.get(), before, total, height);
    app.sub_scroll.set(up);
    let top = total.saturating_sub(height + up).min(u16::MAX as usize) as u16;
    text.scroll((top, 0)).render(body, buf);
    up
}
