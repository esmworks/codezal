//! Drawing.

use codezal_protocol::ToolCallStatus;
use ratatui::layout::{Constraint, Layout, Position};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, Entry};
use crate::markdown::{clean, plain, render_cached, Blocks};

/// Tool output lines shown under a tool call.
const TOOL_PREVIEW_LINES: usize = 6;

/// An entry as last drawn, with its lines wrapped to `width`.
struct Drawn {
    entry: Entry,
    width: u16,
    lines: Vec<Line<'static>>,
    rows: usize,
    /// The answer's Markdown blocks, so a growing answer redraws only its last block.
    blocks: Blocks,
}

/// Lines of the transcript, kept per entry. Drawing Markdown and wrapping lines costs time in proportion to the
/// whole conversation, while a frame changes at most the last few entries: an entry is drawn again only when it
/// or the width differs from the last time.
#[derive(Default)]
pub struct DrawCache {
    drawn: Vec<Drawn>,
}

impl DrawCache {
    /// Brings the cache up to date with `entries` and returns each entry's height in rows.
    fn update(&mut self, entries: &[Entry], width: u16) -> Vec<usize> {
        self.drawn.truncate(entries.len());
        for (i, e) in entries.iter().enumerate() {
            if let Some(d) = self.drawn.get(i) {
                if d.width == width && d.entry == *e {
                    continue;
                }
            }
            let mut blocks = self
                .drawn
                .get_mut(i)
                .map(|d| std::mem::take(&mut d.blocks))
                .unwrap_or_default();
            let lines = entry_lines(e, &mut blocks);
            let rows = Paragraph::new(lines.clone())
                .wrap(Wrap { trim: false })
                .line_count(width);
            let d = Drawn {
                entry: e.clone(),
                width,
                lines,
                rows,
                blocks,
            };
            match self.drawn.get_mut(i) {
                Some(slot) => *slot = d,
                None => self.drawn.push(d),
            }
        }
        self.drawn.iter().map(|d| d.rows).collect()
    }
}

/// Which rows to draw: the entries from `first` on, skipping `skip` rows of the first.
fn window(rows: &[usize], height: usize, up: usize) -> (usize, usize) {
    let total: usize = rows.iter().sum();
    let top = total.saturating_sub(height).saturating_sub(up);
    let mut first = 0;
    let mut above = 0;
    while first < rows.len() && above + rows[first] <= top {
        above += rows[first];
        first += 1;
    }
    (first, top - above)
}

fn entry_lines(e: &Entry, blocks: &mut Blocks) -> Vec<Line<'static>> {
    let dim = Style::default().fg(Color::DarkGray);
    let mut lines: Vec<Line<'static>> = Vec::new();
    match e {
        Entry::User(t) => {
            for (i, l) in clean(t).lines().enumerate() {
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
        Entry::Agent(t) => lines.extend(render_cached(t, blocks)),
        Entry::Thought(t) => lines.extend(plain(t, dim)),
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
                Span::styled(clean(title), Style::default().fg(Color::Blue)),
            ]));
            let output = clean(output);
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
                lines.push(Line::from(format!("{mark} {}", clean(&p.content))));
            }
        }
        Entry::Info(t) => lines.extend(plain(t, dim)),
        Entry::Error(t) => lines.extend(plain(t, Style::default().fg(Color::Red))),
    }
    lines.push(Line::default());
    lines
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

    // Only the entries that reach the screen are handed to the paragraph.
    let mut cache = app.draw_cache.borrow_mut();
    let rows = cache.update(&app.entries, main.width);
    let (first, skip) = window(&rows, main.height as usize, app.scroll_up as usize);
    let mut lines = Vec::new();
    let mut taken = 0;
    for d in &cache.drawn[first..] {
        if taken >= skip + main.height as usize {
            break;
        }
        lines.extend(d.lines.iter().cloned());
        taken += d.rows;
    }
    drop(cache);
    let para = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false });
    f.render_widget(para.scroll((skip as u16, 0)), main);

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
        parts.push(context_label(used, size));
    }
    let head = parts.join(" · ");
    // The folder goes last and gives way first: what is left of the row after the rest, cut from the left so the
    // end of the path, the part that tells folders apart, stays visible.
    let room = (status.width as usize).saturating_sub(head.chars().count() + 3);
    let path = fit_path(&home_relative(&app.cwd), room);
    let text = if path.is_empty() {
        head
    } else {
        format!("{head} · {path}")
    };
    f.render_widget(
        Paragraph::new(Line::styled(text, Style::default().fg(Color::DarkGray))),
        status,
    );
}

/// Context use as tokens and a share of the window. Tokens are shown because a short conversation stays under 1%
/// of a large window for a while, and a bare "0%" reads as if nothing were counted.
fn context_label(used: u64, size: u64) -> String {
    let pct = match (used * 100).checked_div(size) {
        None => return format!("context {}", tokens(used)),
        Some(0) if used > 0 => "<1%".to_string(),
        Some(p) => format!("{p}%"),
    };
    format!("context {}/{} {pct}", tokens(used), tokens(size))
}

fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=9_999 => format!("{:.1}k", n as f64 / 1000.0),
        10_000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// Writes the home folder as `~`.
fn home_relative(path: &str) -> String {
    let Some(home) = std::env::var_os("HOME").map(|h| h.to_string_lossy().into_owned()) else {
        return path.to_string();
    };
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return path.to_string();
    }
    match path.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Keeps the end of `path` within `width` characters, marking a cut with `…`.
fn fit_path(path: &str, width: usize) -> String {
    let n = path.chars().count();
    if n <= width {
        return path.to_string();
    }
    if width < 2 {
        return String::new();
    }
    let tail: String = path.chars().skip(n - (width - 1)).collect();
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rows_on_screen_are_drawn() {
        // Entries of 3, 4 and 5 rows; a screen of 6 rows.
        let rows = [3, 4, 5];
        assert_eq!(window(&rows, 6, 0), (1, 3));
        assert_eq!(window(&rows, 6, 2), (1, 1));
        assert_eq!(window(&rows, 6, 5), (0, 1));
        assert_eq!(window(&rows, 6, 100), (0, 0));
        assert_eq!(window(&rows, 20, 0), (0, 0));
        assert_eq!(window(&[], 6, 0), (0, 0));
    }

    #[test]
    fn an_entry_is_drawn_again_only_when_it_changes() {
        let mut cache = DrawCache::default();
        let mut entries = vec![Entry::Info("a".into()), Entry::Agent("one".into())];
        assert_eq!(cache.update(&entries, 40), [2, 2]);
        let first = cache.drawn[0].lines.as_ptr();
        entries[1] = Entry::Agent("one\n\ntwo".into());
        assert_eq!(cache.update(&entries, 40), [2, 4]);
        assert_eq!(cache.drawn[0].lines.as_ptr(), first);
        assert_eq!(cache.update(&entries, 2), [2, 6]);
        entries.pop();
        assert_eq!(cache.update(&entries, 2), [2]);
    }

    #[test]
    fn small_use_is_not_shown_as_zero() {
        assert_eq!(context_label(1_600, 200_000), "context 1.6k/200k <1%");
        assert_eq!(context_label(0, 200_000), "context 0/200k 0%");
        assert_eq!(context_label(50_000, 200_000), "context 50k/200k 25%");
        assert_eq!(
            context_label(1_200_000, 1_000_000),
            "context 1.2M/1.0M 120%"
        );
        assert_eq!(context_label(5, 0), "context 5");
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(fit_path("~/Documents/codezal", 30), "~/Documents/codezal");
        assert_eq!(fit_path("~/Documents/codezal", 8), "…codezal");
        assert_eq!(fit_path("~/Documents/codezal", 1), "");
        assert_eq!(fit_path("ğüşiöç/çalışma", 8), "…çalışma");
    }

    #[test]
    fn home_is_written_as_tilde() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(home_relative(&format!("{home}/x/y")), "~/x/y");
        assert_eq!(home_relative(&home), "~");
        assert_eq!(
            home_relative(&format!("{home}other")),
            format!("{home}other")
        );
        assert_eq!(home_relative("/opt/x"), "/opt/x");
    }
}
