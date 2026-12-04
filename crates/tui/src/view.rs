//! Drawing.

use codezal_protocol::ToolCallStatus;
use ratatui::layout::{Constraint, Layout, Position};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, Entry};

/// Tool output lines shown under a tool call.
const TOOL_PREVIEW_LINES: usize = 6;
/// Transcript lines kept for drawing.
const MAX_LINES: usize = 5000;

fn transcript(app: &App) -> Text<'static> {
    let dim = Style::default().fg(Color::DarkGray);
    let mut lines: Vec<Line<'static>> = Vec::new();
    for e in &app.entries {
        match e {
            Entry::User(t) => {
                for (i, l) in t.lines().enumerate() {
                    let prefix = if i == 0 { "› " } else { "  " };
                    lines.push(Line::from(vec![
                        Span::styled(
                            prefix,
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(l.to_string(), Style::default().add_modifier(Modifier::BOLD)),
                    ]));
                }
            }
            Entry::Agent(t) => lines.extend(t.lines().map(|l| Line::from(l.to_string()))),
            Entry::Thought(t) => lines.extend(t.lines().map(|l| Line::styled(l.to_string(), dim))),
            Entry::Tool {
                title,
                status,
                output,
                ..
            } => {
                let (mark, color) = match status {
                    ToolCallStatus::Pending => ("○", Color::Yellow),
                    ToolCallStatus::InProgress => ("◐", Color::Yellow),
                    ToolCallStatus::Completed => ("✓", Color::Green),
                    ToolCallStatus::Failed => ("✗", Color::Red),
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{mark} "), Style::default().fg(color)),
                    Span::styled(title.clone(), Style::default().fg(Color::Blue)),
                ]));
                let out: Vec<&str> = output.lines().collect();
                for l in out.iter().take(TOOL_PREVIEW_LINES) {
                    lines.push(Line::styled(format!("  {l}"), dim));
                }
                if out.len() > TOOL_PREVIEW_LINES {
                    lines.push(Line::styled(
                        format!("  … {} more lines", out.len() - TOOL_PREVIEW_LINES),
                        dim,
                    ));
                }
            }
            Entry::Plan(entries) => {
                for p in entries {
                    let mark = match p.status.as_str() {
                        "completed" => "[x]",
                        "in_progress" => "[>]",
                        _ => "[ ]",
                    };
                    lines.push(Line::from(format!("{mark} {}", p.content)));
                }
            }
            Entry::Info(t) => lines.extend(t.lines().map(|l| Line::styled(l.to_string(), dim))),
            Entry::Error(t) => lines.extend(
                t.lines()
                    .map(|l| Line::styled(l.to_string(), Style::default().fg(Color::Red))),
            ),
        }
        lines.push(Line::default());
    }
    // Only the end of a long transcript is drawn: scrolling offsets are 16-bit, and nobody pages that far back.
    if lines.len() > MAX_LINES {
        lines.drain(..lines.len() - MAX_LINES);
    }
    Text::from(lines)
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    let input_lines = app.input.split('\n').count().clamp(1, 6) as u16;
    let permission_height = if app.permission.is_some() { 3 } else { 0 };
    let [main, perm, input, status] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(permission_height),
        Constraint::Length(input_lines + 2),
        Constraint::Length(1),
    ])
    .areas(area);

    let para = Paragraph::new(transcript(app)).wrap(Wrap { trim: false });
    let total = para.line_count(main.width).min(u16::MAX as usize) as u16;
    let max_up = total.saturating_sub(main.height);
    let up = app.scroll_up.min(max_up);
    f.render_widget(para.scroll((max_up - up, 0)), main);

    if let Some(p) = &app.permission {
        let text = Line::from(vec![
            Span::styled("Allow ", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(p.title()),
            Span::styled(
                "?  y yes · a always · n no",
                Style::default().fg(Color::DarkGray),
            ),
        ]);
        f.render_widget(
            Paragraph::new(text).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Yellow)),
            ),
            perm,
        );
    }

    let hint = if app.busy {
        " working · Enter adds to the turn · Esc stops "
    } else {
        " message "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(hint, Style::default().fg(Color::DarkGray)));
    let inner = block.inner(input);
    f.render_widget(Paragraph::new(app.input.clone()).block(block), input);
    if app.permission.is_none() {
        let before: String = app.input.chars().take(app.cursor).collect();
        let row = before.matches('\n').count() as u16;
        let col = before
            .rsplit('\n')
            .next()
            .map(|l| l.chars().count())
            .unwrap_or(0) as u16;
        f.set_cursor_position(Position::new(
            inner.x + col.min(inner.width.saturating_sub(1)),
            inner.y + row.min(inner.height.saturating_sub(1)),
        ));
    }

    let mut parts = vec!["codezal".to_string()];
    if let Some(t) = &app.title {
        parts.push(t.chars().take(40).collect());
    }
    if !app.mode.is_empty() {
        parts.push(app.mode.clone());
    }
    if !app.model.is_empty() {
        parts.push(app.model.clone());
    }
    if let Some((used, size)) = app.context {
        if let Some(pct) = (used * 100).checked_div(size) {
            parts.push(format!("context {pct}%"));
        }
    }
    parts.push(app.cwd.clone());
    f.render_widget(
        Paragraph::new(Line::styled(
            parts.join(" · "),
            Style::default().fg(Color::DarkGray),
        )),
        status,
    );
}
