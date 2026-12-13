//! Drawing.

use std::time::Duration;

use codezal_protocol::{ToolCallStatus, ToolKind};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::app::{App, Entry, Page, Top};
use crate::keys::Action;
use crate::markdown::clean;
use crate::theme::{current as theme, fg};

mod dialogs;
mod entries;
mod hang;
mod labels;
mod pages;
mod plan;
mod thought;
mod transcript;
use dialogs::{draw_menu, draw_picker, draw_question, permission_lines};
use labels::fit_path;
pub(crate) use labels::{cache_label, context_label, cost_label, home_relative, tokens};
use pages::{draw_job, draw_subagent};
use plan::{plan_lines, turn_plan};
use transcript::{draw_transcript, held, hold, settle_scroll, window};
pub use transcript::{DrawCache, Target};

/// The marks the line over the input turns through while a turn runs, one every `SPIN_EVERY`.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub const SPIN_EVERY: Duration = Duration::from_millis(100);

/// The line over the input while a turn runs, so a long step does not look stuck: a mark that keeps turning, what
/// the turn is doing, how long it has run, and about how many tokens the model has written, counted as four
/// characters each since the provider says how many only once the turn ends.
fn activity_line(app: &App, width: u16) -> Line<'static> {
    let dim = fg(theme().dim);
    let accent = fg(theme().warning);
    let since = app.turn_started();
    let asking = app.permission.is_some();
    let mark = match since {
        // A question waits for you, not for the model: nothing turns.
        _ if asking => "?",
        Some(t) => {
            // The index is taken modulo the length, so the lookup always hits.
            SPINNER
                .get((t.elapsed().as_millis() / SPIN_EVERY.as_millis()) as usize % SPINNER.len())
                .copied()
                .unwrap_or_default()
        }
        None => SPINNER.first().copied().unwrap_or_default(),
    };
    let mut details = Vec::new();
    if let Some(t) = since {
        details.push(turn_label(t.elapsed()));
    }
    if app.turn_out > 0 {
        details.push(format!("↓ ~{} tokens", tokens(app.turn_out as u64 / 4)));
    }
    let mut spans = vec![
        Span::styled(format!("{mark} "), accent),
        Span::styled(format!("{}…", doing(&app.entries, asking)), accent),
    ];
    if !details.is_empty() {
        spans.push(Span::styled(format!(" ({})", details.join(" · ")), dim));
    }
    cut_line(spans, width as usize)
}

/// What the running turn does now, read from its last entries: waits for an answer to a question, runs a call,
/// waits for its subagents, thinks, writes, or only works between them.
fn doing(entries: &[Entry], asking: bool) -> String {
    if asking {
        return "Waiting for your answer".into();
    }
    let start = entries
        .iter()
        .rposition(Entry::starts_turn)
        .map_or(0, |u| u + 1);
    let turn = entries.get(start..).unwrap_or_default();
    let running = |e: &&Entry| {
        matches!(
            e,
            Entry::Tool {
                status: ToolCallStatus::Pending | ToolCallStatus::InProgress,
                ..
            }
        )
    };
    let call = turn.iter().rev().filter(running).find_map(|e| match e {
        Entry::Tool {
            title,
            kind,
            about,
            subagent: false,
            ..
        } => Some((title, *kind, about)),
        _ => None,
    });
    let subagents = turn
        .iter()
        .filter(running)
        .filter(|e| e.is_subagent())
        .count();
    match (call, turn.last()) {
        // A command the model said what it does for reads as that.
        (Some((_, _, about)), _) if !about.is_empty() => clean(about),
        (Some((title, kind, _)), _) => {
            let title = clean(title);
            let title = title.lines().next().unwrap_or_default().trim();
            match kind {
                Some(ToolKind::Execute) => format!("Running {title}"),
                _ => title.to_string(),
            }
        }
        _ if subagents == 1 => "Waiting for a subagent".into(),
        _ if subagents > 1 => format!("Waiting for {subagents} subagents"),
        (None, Some(Entry::Thought(_))) => "Thinking".into(),
        (None, Some(Entry::Agent(_))) => "Writing".into(),
        _ => "Working".into(),
    }
}

/// A bar at the right edge of `area` when the text is longer than it: where the rows on screen sit among all
/// `total` of them, `up` rows from the bottom. It takes the column the inset keeps clear of text.
fn draw_scrollbar(buf: &mut Buffer, area: Rect, total: usize, up: usize) {
    let height = area.height as usize;
    if total <= height || height == 0 || area.width == 0 {
        return;
    }
    let top = total - height - up.min(total - height);
    let thumb = (height * height / total).clamp(1, height);
    let start = top * (height - thumb) / (total - height);
    let x = area.x + area.width - 1;
    for r in 0..height {
        let (symbol, style) = if (start..start + thumb).contains(&r) {
            ("┃", Style::default().fg(Color::Gray))
        } else {
            ("│", Style::default().fg(Color::Rgb(60, 60, 66)))
        };
        buf[(x, area.y + r as u16)]
            .set_symbol(symbol)
            .set_style(style);
    }
}

/// How long a turn ran, to the second: "45s", "3m 12s", "1h 5m".
fn turn_label(t: Duration) -> String {
    let s = t.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// `spans` in at most `width` columns: the span that crosses the edge is cut and the rest are left out.
fn cut_line(spans: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let mut out = Vec::new();
    let mut room = width;
    for s in spans {
        let n = s.content.chars().count();
        if n <= room {
            room -= n;
            out.push(s);
        } else {
            out.push(Span::styled(cut(&s.content, room), s.style));
            break;
        }
    }
    Line::from(out)
}

/// The messages waiting for the turn to end, one line each, the oldest first; at most three, then how many more.
fn queued_lines(queued: &[String]) -> Vec<Line<'static>> {
    const SHOWN: usize = 3;
    let dim = fg(theme().dim);
    let mut lines: Vec<Line> = queued
        .iter()
        .take(SHOWN)
        .map(|q| {
            let first = q.lines().next().unwrap_or_default();
            let more = if q.contains('\n') { " …" } else { "" };
            Line::from(vec![
                Span::styled(" ↳ after the turn: ", dim),
                Span::raw(format!("{}{more}", clean(first))),
            ])
        })
        .collect();
    if queued.len() > SHOWN {
        lines.push(Line::styled(
            format!(" ↳ and {} more", queued.len() - SHOWN),
            dim,
        ));
    }
    lines
}

/// Rows the input grows to before it scrolls.
const INPUT_ROWS: usize = 6;

/// The input's text in rows of at most `width` columns, a line too long for one going on in the next, and the row
/// and column of the cursor (`cursor` counts characters). The cursor at the end of a full row starts the next one,
/// so that it is always seen.
fn input_rows(text: &str, cursor: usize, width: usize) -> (Vec<String>, (usize, usize)) {
    let width = width.max(1);
    let (mut rows, mut row, mut col) = (vec![String::new()], 0, 0);
    let mut at = None;
    for (i, c) in text.chars().enumerate() {
        if i == cursor {
            at = Some((row, col));
        }
        if c == '\n' {
            rows.push(String::new());
            (row, col) = (row + 1, 0);
            continue;
        }
        let w = Span::raw(c.to_string()).width();
        if col + w > width && col > 0 {
            rows.push(String::new());
            (row, col) = (row + 1, 0);
            if i == cursor {
                at = Some((row, 0));
            }
        }
        // `row` is always the last row here.
        if let Some(last) = rows.last_mut() {
            last.push(c);
        }
        col += w;
    }
    let at = at.unwrap_or_else(|| {
        if col >= width {
            rows.push(String::new());
            (row + 1, 0)
        } else {
            (row, col)
        }
    });
    (rows, at)
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    // The input has borders above and below only, so its text has the whole width.
    let (input_text, cursor_at) = input_rows(
        &app.composer.input,
        app.composer.cursor,
        area.width as usize,
    );
    let input_lines = input_text.len().clamp(1, INPUT_ROWS) as u16;
    // The question with what it is about and its numbered answers, inside a frame; it may take up to half the
    // screen, so the transcript above it stays in sight.
    let permission = app.permission.as_ref().map(|p| {
        let room = (area.height / 2).saturating_sub(2).max(6) as usize;
        permission_lines(p, area.width.saturating_sub(2), room)
    });
    let permission_height = permission.as_ref().map_or(0, |l| l.len() as u16 + 2);
    let waiting = queued_lines(&app.queued);
    // The turn's plan stays in sight under the line that says what the turn does; opened, it may take a third of
    // the screen.
    let plan = turn_plan(&app.entries).filter(|_| app.busy()).map(|p| {
        plan_lines(
            p,
            app.plan_open,
            (area.height / 3).max(2) as usize,
            area.width,
        )
    });
    let plan_height = plan.as_ref().map_or(0, |l| l.len() as u16);
    let [main, perm, queue, doing, planned, input, status] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(permission_height),
        Constraint::Length(waiting.len() as u16),
        Constraint::Length(u16::from(app.busy())),
        Constraint::Length(plan_height),
        Constraint::Length(input_lines + 2),
        Constraint::Length(2),
    ])
    .areas(area);

    // Only the entries that reach the screen are drawn.
    let up = match &app.page {
        Page::Subagent(v) => {
            app.targets.borrow_mut().clear();
            draw_subagent(f.buffer_mut(), main, app, v)
        }
        Page::Job(v) => {
            app.targets.borrow_mut().clear();
            (draw_job(f.buffer_mut(), main, app, v), None)
        }
        Page::Transcript => {
            let mut cache = app.draw_cache.borrow_mut();
            cache.thoughts = app.show_thoughts;
            cache.live = app.busy();
            let rows = cache.update(
                &app.entries,
                main.width,
                app.expand_tools,
                &app.open,
                Some(app.busy()),
                &app.turn_took,
            );
            let total: usize = rows.iter().sum();
            let before = app.drawn_rows.replace(total);
            let height = main.height as usize;
            let up = match held(app, &cache) {
                Some((at, row)) => hold(total, at, row, height),
                None => settle_scroll(app.scroll_up.get(), before, total, height),
            };
            app.scroll_up.set(up);
            let (first, skip) = window(&rows, main.height as usize, up);
            draw_transcript(f.buffer_mut(), main, &cache.drawn, first, skip);
            *app.targets.borrow_mut() = cache.targets(first, skip, main.height as usize);
            (up, Some((main, total)))
        }
    };
    let (up, bar) = up;
    app.transcript.set(main);
    if let Some(sel) = app.selection {
        let text = select(f.buffer_mut(), main, sel.anchor, sel.head);
        if sel.copy {
            *app.copied.borrow_mut() = Some(text);
        }
    }
    // Drawn after the selection is read, so copied text never takes the bar with it.
    if let Some((area, total)) = bar {
        draw_scrollbar(f.buffer_mut(), area, total, up);
    }
    let keys = crate::keys::current();
    app.latest.set(None);
    if up > 0 && main.height > 0 {
        // The same keys go to the latest on every page, so the bar names them everywhere.
        let latest = match keys.label(Action::ScrollBottom) {
            Some(k) => format!(" ↓ Jump to latest · {k} "),
            None => " ↓ Jump to latest ".to_string(),
        };
        // Only the label takes a click: the rest of its row is still the transcript, to select from.
        let width = (Line::raw(latest.as_str()).width() as u16).min(main.width);
        let bar = Rect::new(
            main.x + (main.width - width) / 2,
            main.y + main.height - 1,
            width,
            1,
        );
        f.render_widget(
            Paragraph::new(Line::styled(
                latest,
                Style::default().add_modifier(Modifier::REVERSED),
            )),
            bar,
        );
        app.latest.set(Some(bar));
    }

    if let Some(text) = permission {
        f.render_widget(
            Paragraph::new(text).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(fg(theme().permission)),
            ),
            perm,
        );
    }

    let dim = fg(theme().dim);
    f.render_widget(Paragraph::new(waiting), queue);
    if app.busy() {
        f.render_widget(Paragraph::new(activity_line(app, doing.width)), doing);
    }
    app.plan_bar.set(plan.is_some().then_some(planned));
    if let Some(lines) = plan {
        f.render_widget(Paragraph::new(lines), planned);
    }
    let menu = app.menu();
    let search_hint = app
        .search
        .as_ref()
        .map(|s| s.hint(keys.label(Action::HistorySearch).as_deref()));
    // What the keys bound to them do during a turn, for those that have one. An agent without steering gets a
    // message sent during a turn only after it, whichever key sent it.
    let working = if app.peer.steering {
        &[
            (Action::Send, "adds to the turn"),
            (Action::Queue, "sends after it"),
            (Action::Stop, "stops"),
        ][..]
    } else {
        &[(Action::Send, "sends after it"), (Action::Stop, "stops")][..]
    }
    .iter()
    .filter_map(|(a, what)| keys.label(*a).map(|k| format!("{k} {what}")))
    .collect::<Vec<_>>()
    .join(" · ");
    let working = format!(" {working} ");
    let hint = if app.sub_view().is_some() {
        " subagent · ←→ others · ↑ back · ↓ list · PgUp PgDn scroll · Esc Esc stop "
    } else if app.job_view().is_some() {
        " background command · ↑ back · ↓ list · PgUp PgDn scroll · Esc Esc stop "
    } else if let Some(h) = &search_hint {
        h.as_str()
    } else if menu.first().is_some_and(|i| i.sigil == '@') {
        " ↑↓ choose · Tab or Enter put it in · Esc close "
    } else if !menu.is_empty() {
        " ↑↓ choose · Tab complete · Enter run · Esc close "
    } else if app.composer.pastes.shown_in(&app.composer.input) {
        " message · paste again to expand "
    } else {
        " message "
    };
    let mut block = Block::default()
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_style(dim)
        .title(Span::styled(hint, dim));
    // During a turn what the keys do sits at the right end, apart from the line over the input that says what the
    // turn does; a note shown for a moment takes its place.
    if let Some((note, _)) = &app.flash {
        block = block.title(Line::styled(format!(" {note} "), fg(theme().success)).right_aligned());
    } else if app.busy() && hint.starts_with(" message") {
        block = block.title(Line::styled(working, dim).right_aligned());
    }
    let inner = block.inner(input);
    // The rows around the cursor, when there are more than fit.
    let (row, col) = cursor_at;
    let first = row.saturating_sub(inner.height.saturating_sub(1) as usize);
    let shown: Vec<Line> = input_text
        .into_iter()
        .skip(first)
        .take(inner.height as usize)
        .map(Line::raw)
        .collect();
    f.render_widget(Paragraph::new(shown).block(block), input);
    if app.permission.is_none() {
        f.set_cursor_position(Position::new(
            inner.x + (col as u16).min(inner.width.saturating_sub(1)),
            inner.y + ((row - first) as u16).min(inner.height.saturating_sub(1)),
        ));
    }

    if !menu.is_empty() {
        draw_menu(
            f.buffer_mut(),
            main,
            input,
            &menu,
            app.composer.menu_selected,
            app.composer.menu_first,
        );
    }
    // A permission question wins over a picker: the picker waits under it.
    if app.top() == Top::Picker {
        draw_picker(f, area, &app.picker, &app.picker_rows);
    }
    if let (Top::Question, Some(q)) = (app.top(), &app.question) {
        draw_question(f, area, q);
    }

    let [first_line, second_line] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(status);
    let width = status.width as usize;
    // First line: the folder and branch, and the session's title on the right.
    // A long title is cut with an ellipsis, so it does not read as a word broken off.
    let title = app.title.as_deref().map(|t| cut(t, 40)).unwrap_or_default();
    let place_room = width.saturating_sub(title.chars().count() + 2);
    let mut place = home_relative(&app.cwd);
    if let Some(b) = &app.branch {
        place = format!("{place} ({b})");
    }
    f.render_widget(
        Paragraph::new(Line::styled(fit_path(&place, place_room), dim)),
        first_line,
    );
    f.render_widget(
        Paragraph::new(Line::styled(title, dim)).alignment(Alignment::Right),
        first_line,
    );
    // Second line: context and tokens on the left, the model and mode on the right.
    let mut left = Vec::new();
    if let Some((used, size)) = app.context {
        left.push(context_label(used, size));
    }
    if app.tokens != (0, 0) {
        left.push(format!(
            "↑{} ↓{}",
            tokens(app.tokens.0),
            tokens(app.tokens.1)
        ));
    }
    if let Some(read) = app.cache_read {
        left.push(cache_label(read, app.tokens.0));
    }
    if let Some(c) = &app.cost {
        left.push(cost_label(c));
    }
    let alarm = app.alarm.as_ref().and_then(crate::jobs::Alarm::label);
    match (crate::jobs::status_label(&app.jobs), alarm) {
        (Some(jobs), Some(alarm)) => left.push(format!("{jobs} · {alarm} · /jobs")),
        (Some(one), None) | (None, Some(one)) => left.push(format!("{one} · /jobs")),
        (None, None) => {}
    }
    // The thinking level is shown once it is set, next to the model it applies to.
    let thinking = match app.thinking.as_str() {
        "" | "default" => String::new(),
        level => format!("thinking {level}"),
    };
    let right: Vec<&str> = [
        app.agent_label().unwrap_or_default(),
        crate::app::model_label(&app.model),
        thinking.as_str(),
        app.mode.as_str(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect();
    f.render_widget(
        Paragraph::new(Line::styled(left.join(" · "), dim)),
        second_line,
    );
    f.render_widget(
        Paragraph::new(Line::styled(right.join(" · "), dim)).alignment(Alignment::Right),
        second_line,
    );
}

/// `s` in at most `room` columns, ending in an ellipsis when it was cut. Counts chars, which is the width of
/// the banner's own text.
fn cut(s: &str, room: usize) -> String {
    if s.chars().count() <= room {
        return s.to_string();
    }
    if room == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(room.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Marks the cells from `a` to `b` in reading order, as a terminal's own selection does, and returns their text:
/// a line per row without the spaces at its end. A wide character fills two cells and is taken once.
fn select(buf: &mut Buffer, area: Rect, a: Position, b: Position) -> String {
    let (start, end) = if (a.y, a.x) <= (b.y, b.x) {
        (a, b)
    } else {
        (b, a)
    };
    let right = area.x + area.width;
    let mut rows = Vec::new();
    for y in start.y.max(area.y)..=end.y.min(area.bottom().saturating_sub(1)) {
        let from = if y == start.y { start.x } else { area.x };
        let to = if y == end.y { end.x + 1 } else { right }.min(right);
        let mut line = String::new();
        let mut covered = 0;
        for x in from..to {
            let cell = &mut buf[(x, y)];
            cell.set_style(theme().selection_style());
            if covered > 0 {
                covered -= 1;
                continue;
            }
            let symbol = cell.symbol();
            line.push_str(symbol);
            covered = Span::raw(symbol).width().saturating_sub(1);
        }
        rows.push(line.trim_end().to_string());
    }
    rows.join("\n").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::dialogs::wrap_words;
    use super::entries::*;
    use super::transcript::*;
    use super::*;

    #[test]
    fn the_input_wraps_long_lines_and_knows_where_the_cursor_is() {
        let rows = |t: &str, c, w| input_rows(t, c, w);
        assert_eq!(rows("", 0, 5), (vec![String::new()], (0, 0)));
        assert_eq!(
            rows("abcdefg", 7, 5),
            (vec!["abcde".into(), "fg".into()], (1, 2))
        );
        assert_eq!(rows("abcdefg", 5, 5).1, (1, 0), "the first of the next row");
        assert_eq!(rows("abcdefg", 2, 5).1, (0, 2));
        // At the end of a full row the cursor starts a row of its own.
        assert_eq!(
            rows("abcde", 5, 5),
            (vec!["abcde".into(), String::new()], (1, 0))
        );
        assert_eq!(
            rows("ab\ncd", 4, 5),
            (vec!["ab".into(), "cd".into()], (1, 1))
        );
        // A wide character that does not fit goes to the next row whole.
        assert_eq!(
            rows("abcd漢", 5, 5).0,
            vec!["abcd".to_string(), "漢".into()]
        );
    }

    fn render_picker(stack: &[crate::picker::Screen]) -> String {
        let backend = ratatui::backend::TestBackend::new(90, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let rows = std::cell::Cell::new(0);
        terminal
            .draw(|f| draw_picker(f, f.area(), stack, &rows))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_key_field_shows_dots_and_never_the_key() {
        use crate::picker::{Kind, Screen};
        let providers = Screen::new(Kind::Providers, "Providers");
        let mut key = Screen::key_field(
            "deepseek",
            "DeepSeek",
            vec!["Paste or type the API key for DeepSeek.".into()],
        );
        key.paste("sk-secret-4242\n");
        let screen = render_picker(&[providers, key]);
        assert!(!screen.contains("secret"), "{screen}");
        assert!(!screen.contains("4242"), "{screen}");
        assert!(screen.contains("••••••••••••••  14 characters"), "{screen}");
        assert!(screen.contains("Providers › DeepSeek key"), "{screen}");
        assert!(screen.contains("Enter check and save"), "{screen}");
    }

    #[test]
    fn the_command_list_sits_above_the_input_with_the_selection_marked() {
        let agent: Vec<crate::slash::AgentCommand> = (0..10)
            .map(|i| crate::slash::AgentCommand::new(&format!("skill:s{i}"), &format!("skill {i}")))
            .collect();
        let items = crate::slash::matches("/", &agent);
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 20));
        let main = Rect::new(0, 0, 60, 16);
        let input = Rect::new(0, 16, 60, 3);
        // The first of the agent's commands, after the built-in ones.
        let first_skill = crate::slash::BUILT_IN.len();
        draw_menu(&mut buf, main, input, &items, first_skill, first_skill - 7);
        let row = |y: u16| -> String {
            (0..60)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
        };
        // Eight rows and a count, ending on the row above the input.
        assert_eq!(row(15), format!("   ({}/{})", first_skill + 1, items.len()));
        assert!(row(14).starts_with(" › /skill:s0"), "{}", row(14));
        let top = format!("   /{}", crate::slash::BUILT_IN[first_skill - 7].0);
        assert!(row(7).starts_with(&top), "{}", row(7));
        assert_eq!(row(6), "");
        // The selected row's colour reaches the panel's right edge.
        assert_eq!(buf[(59, 14)].bg, theme().user);
        assert_eq!(buf[(59, 13)].bg, theme().panel);
    }

    #[test]
    fn a_long_command_and_what_it_takes_are_cut_only_when_the_row_is_narrow() {
        let prompt = crate::slash::AgentCommand::from_announced(&serde_json::json!({
            "name": "mcp:weather:forecast", "description": "the forecast",
            "input": {"hint": "<city> [unit] [days]"},
        }))
        .unwrap();
        let items = crate::slash::matches("/mcp:weather", &[prompt]);
        let row = |width: u16| -> String {
            let mut buf = Buffer::empty(Rect::new(0, 0, width, 6));
            let main = Rect::new(0, 0, width, 3);
            let input = Rect::new(0, 3, width, 3);
            draw_menu(&mut buf, main, input, &items, 0, 0);
            (0..width)
                .map(|x| buf[(x, 2)].symbol().to_string())
                .collect::<String>()
        };
        let label = "/mcp:weather:forecast <city> [unit] [days]";
        assert!(
            row(120).contains(&format!("{label}  the forecast")),
            "{}",
            row(120)
        );
        assert!(
            row(60).contains("/mcp:weather:forecast <city> [u…  the forecast"),
            "{}",
            row(60)
        );
    }

    #[test]
    fn a_question_is_wrapped_between_words_and_a_long_word_is_cut() {
        assert_eq!(
            wrap_words("Which database should it use?", 12),
            ["Which", "database", "should it", "use?"]
        );
        assert_eq!(wrap_words("abcdefghij x", 4), ["abcd", "efgh", "ij x"]);
        assert_eq!(wrap_words("", 10), [""]);
    }

    #[test]
    fn a_question_to_allow_shows_the_command_whole_and_numbered_answers() {
        use crate::app::permission::tests::asking;
        use codezal_protocol::PermissionOption;
        let option = |id: &str, kind: &str| PermissionOption {
            option_id: id.into(),
            name: id.into(),
            kind: kind.into(),
        };
        let command = "cd /a/long/folder && python3 -I tests/run.py --flag\necho done";
        let mut p = asking(
            ToolKind::Execute,
            "cd /a/long/folder",
            serde_json::json!({ "command": command }),
            vec![
                option("allow", "allow_once"),
                option("reject", "reject_once"),
            ],
        );
        let lines = texts(&permission_lines(&p, 30, 20));
        assert_eq!(
            lines,
            [
                "Run this command?",
                "",
                "  cd /a/long/folder && python3",
                "  -I tests/run.py --flag",
                "  echo done",
                "",
                "❯ 1. Yes",
                "  2. No",
                "",
                "↑↓ choose · Enter answer · 1-2 · Esc no",
            ]
        );
        // Moved to "No".
        p.selected = 1;
        let lines = texts(&permission_lines(&p, 30, 20));
        assert_eq!(lines[6..8], ["  1. Yes", "❯ 2. No"]);
        // With little room, the command is cut and says how much is left out.
        let lines = texts(&permission_lines(&p, 30, 9));
        assert_eq!(
            lines[2..4],
            ["  cd /a/long/folder && python3", "  … 2 more lines"]
        );
        assert_eq!(lines.len(), 9);
        // Auto mode says why it asks, under what is asked about; the command gives up a row for it.
        p.request.tool_call.meta = Some(serde_json::json!({
            "codezal": { "askReason": "it pushes to the remote, which was not asked for" }
        }));
        let lines = texts(&permission_lines(&p, 30, 20));
        assert_eq!(
            lines[2..10],
            [
                "  cd /a/long/folder && python3",
                "  -I tests/run.py --flag",
                "  echo done",
                "  Why: it pushes to the",
                "  remote, which was not asked",
                "  for",
                "",
                "  1. Yes",
            ]
        );
        let lines = texts(&permission_lines(&p, 30, 12));
        assert_eq!(lines.len(), 12);
        assert_eq!(lines[3], "  … 2 more lines");
    }

    #[test]
    fn a_selection_takes_the_text_in_reading_order() {
        let mut buf = Buffer::with_lines(["one two   ", "three     ", "four five "]);
        let area = buf.area;
        // From "two" on the first row to "four" on the last, dragged backwards.
        let text = select(&mut buf, area, Position::new(3, 2), Position::new(4, 0));
        assert_eq!(text, "two\nthree\nfour");
        assert!(buf[(4, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(3, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(4, 2)].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn a_wide_character_is_taken_once() {
        let mut buf = Buffer::with_lines(["a界b  "]);
        let area = buf.area;
        assert_eq!(
            select(&mut buf, area, Position::new(0, 0), Position::new(5, 0)),
            "a界b"
        );
    }

    #[test]
    fn a_long_help_row_is_cut_at_the_edge_not_wrapped() {
        let text = "keys\n  Enter  send\n  /skill:pdf  Use this skill whenever the user wants to do anything";
        let lines: Vec<String> = help_lines(text, 30).iter().map(|l| l.to_string()).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], "  Enter  send");
        assert_eq!(lines[2].chars().count(), 30);
        assert!(lines[2].ends_with('…'));
    }

    #[test]
    fn a_git_diff_is_coloured_by_its_lines_and_says_what_it_left_out() {
        let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n same\tx";
        let mut shown = crate::gitdiff::shown(text, &["y".into()], false);
        shown.more = 3;
        let lines = git_diff_lines(&shown);
        let p = theme();
        let colour = |i: usize| lines[i].style.fg;
        assert_eq!(colour(0), Some(p.accent));
        assert_eq!(colour(1), Some(p.dim));
        assert_eq!(colour(3), Some(p.dim));
        assert_eq!(colour(4), Some(p.removed));
        assert_eq!(colour(5), Some(p.added));
        assert_eq!(colour(6), None);
        // Tabs become spaces, as everywhere in the transcript.
        assert_eq!(lines[6].to_string(), " same   x");
        assert_eq!(lines[7].to_string(), "untracked files");
        assert_eq!(colour(8), Some(p.added));
        assert_eq!(
            lines.last().unwrap().to_string(),
            "… 3 more lines; run git diff to see all"
        );
    }

    #[test]
    fn the_banner_writes_the_word_then_the_help() {
        let text = |w| -> Vec<String> {
            banner_lines(w, None)
                .iter()
                .map(|l| l.to_string())
                .collect()
        };
        let wide = text(200);
        assert_eq!(wide.len(), WORDMARK.len() + 2);
        for (line, row) in wide.iter().zip(WORDMARK) {
            assert!(line.trim_start().starts_with(row.trim_start()), "{line}");
        }
        assert!(wide[3].ends_with(env!("CARGO_PKG_VERSION")));
        assert_eq!(wide[4], "");
        assert_eq!(
            wide[5].trim_start(),
            crate::app::start_line(crate::keys::current())
        );
        // In the middle: as much room on the left as on the right, to a column. The word's last row is its widest,
        // with the version; the rows start at one column, so the word stays whole.
        let left = |l: &str| l.len() - l.trim_start().len();
        let right = |l: &str| 200 - l.chars().count();
        for l in [&wide[3], &wide[5]] {
            assert!(left(l).abs_diff(right(l)) <= 1, "{l}");
        }
        assert!(wide[1..4].iter().all(|l| left(l) == left(&wide[3])));
        // The start line fits an 80-column terminal whole.
        assert!(
            crate::app::start_line(crate::keys::current())
                .chars()
                .count()
                <= 80
        );
        // Every row of the word is as wide, so the version lines up at its foot.
        assert!(WORDMARK
            .iter()
            .all(|r| r.chars().count() == WORDMARK[0].chars().count()));
        // Too narrow for the word: plain text, and help cut rather than wrapped.
        let narrow = text(30);
        assert_eq!(
            narrow[0].trim_start(),
            format!("codezal {}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(narrow.len(), 3);
        assert!(narrow.iter().all(|l| l.chars().count() <= 30), "{narrow:?}");
        assert!(narrow[2].ends_with('…'));
    }

    #[test]
    fn a_newer_release_is_told_under_the_help() {
        let lines: Vec<String> = banner_lines(
            200,
            Some("codezal 9.0.0 is out: quit and run `codezal update`"),
        )
        .iter()
        .map(|l| l.to_string())
        .collect();
        assert_eq!(lines.len(), WORDMARK.len() + 3);
        assert_eq!(
            lines.last().unwrap().trim(),
            "codezal 9.0.0 is out: quit and run `codezal update`"
        );
    }

    #[test]
    fn scrolling_stops_at_the_top_and_keeps_its_place() {
        // 100 rows on a 20-row screen: at most 80 up, however far the wheel went.
        assert_eq!(settle_scroll(500, 100, 100, 20), 80);
        assert_eq!(settle_scroll(usize::MAX, 100, 100, 20), 80);
        // Following the end, new rows keep it at the end.
        assert_eq!(settle_scroll(0, 100, 130, 20), 0);
        // Reading higher up, 30 new rows move the offset with them.
        assert_eq!(settle_scroll(10, 100, 130, 20), 40);
        // Fewer rows than the screen: nothing to scroll.
        assert_eq!(settle_scroll(5, 0, 10, 20), 0);
        // The last turn's work folded into 80 fewer rows below what is read: it stays on screen.
        assert_eq!(settle_scroll(100, 200, 120, 40), 20);
        // More rows gone than the offset: the end of the transcript.
        assert_eq!(settle_scroll(10, 200, 120, 40), 0);
    }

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
    fn answers_start_in_the_column_of_your_message_text() {
        let entries = vec![Entry::User("hi".into()), Entry::Agent("hello".into())];
        let mut cache = DrawCache::default();
        let rows = cache.update(&entries, 20, false, &HashSet::new(), None, &HashMap::new());
        let area = Rect::new(0, 0, 20, rows.iter().sum::<usize>() as u16);
        let mut buf = Buffer::empty(area);
        draw_transcript(&mut buf, area, &cache.drawn, 0, 0);
        let row = |y: u16| -> String { (0..20).map(|x| buf[(x, y)].symbol()).collect() };
        // The message: padding row, its text, padding row, gap; then the answer.
        assert!(row(1).starts_with(" hi "), "{:?}", row(1));
        assert!(row(4).starts_with(" hello"), "{:?}", row(4));
    }

    #[test]
    fn an_entry_is_drawn_again_only_when_it_changes() {
        let mut cache = DrawCache::default();
        let mut entries = vec![Entry::Info("a".into()), Entry::Agent("one".into())];
        // One content row and a gap each.
        assert_eq!(
            cache.update(&entries, 40, false, &HashSet::new(), None, &HashMap::new()),
            [2, 2]
        );
        let first = cache.drawn[0].lines.as_ptr();
        entries[1] = Entry::Agent("one\n\ntwo".into());
        assert_eq!(
            cache.update(&entries, 40, false, &HashSet::new(), None, &HashMap::new()),
            [2, 4]
        );
        assert_eq!(cache.drawn[0].lines.as_ptr(), first);
        // "one" and "two" wrap in the 2 columns left inside the inset.
        let narrow = 2 + 2 * INSET;
        assert_eq!(
            cache.update(
                &entries,
                narrow,
                false,
                &HashSet::new(),
                None,
                &HashMap::new()
            ),
            [2, 6]
        );
        entries.pop();
        assert_eq!(
            cache.update(
                &entries,
                narrow,
                false,
                &HashSet::new(),
                None,
                &HashMap::new()
            ),
            [2]
        );
    }

    #[test]
    fn panels_add_padding_and_wrap_inside_it() {
        let mut cache = DrawCache::default();
        // A padding row above and below, a gap, and the text wrapped to width - 2.
        let entries = vec![Entry::User("abcdef".into())];
        assert_eq!(
            cache.update(&entries, 8, false, &HashSet::new(), None, &HashMap::new()),
            [4]
        );
        assert_eq!(
            cache.update(&entries, 5, false, &HashSet::new(), None, &HashMap::new()),
            [5]
        );
    }

    fn tool(kind: ToolKind, title: &str, output: &str, status: ToolCallStatus) -> Entry {
        Entry::Tool {
            id: "t".into(),
            title: title.into(),
            kind: Some(kind),
            detail: String::new(),
            status,
            output: output.into(),
            took: Some(std::time::Duration::from_millis(1234)),
            children: Vec::new(),
            subagent: false,
            sub_session: None,
            started: None,
            looks: false,
            about: String::new(),
            diff: None,
        }
    }

    fn subagent(id: &str, calls: usize, status: ToolCallStatus) -> Entry {
        let mut children: Vec<_> = (1..=calls)
            .map(|i| crate::app::SubCall {
                id: format!("{id}/{i}"),
                title: format!("Read f{i}"),
                status: ToolCallStatus::Completed,
            })
            .collect();
        let running = matches!(status, ToolCallStatus::InProgress);
        if let (true, Some(last)) = (running, children.last_mut()) {
            last.status = ToolCallStatus::InProgress;
        }
        Entry::Tool {
            id: id.into(),
            title: format!("explore · find {id}"),
            kind: Some(ToolKind::Other),
            detail: String::new(),
            status,
            output: "the answer\nin lines".into(),
            took: (!running).then(|| std::time::Duration::from_millis(12_300)),
            children,
            subagent: true,
            sub_session: Some(format!("kid-{id}")),
            started: None,
            looks: false,
            about: String::new(),
            diff: None,
        }
    }

    #[test]
    fn subagents_called_together_are_one_list_of_one_row_each() {
        let entries = vec![
            subagent("a", 2, ToolCallStatus::InProgress),
            subagent("b", 3, ToolCallStatus::Completed),
            Entry::Agent("done".into()),
        ];
        let mut cache = DrawCache::default();
        // The heading and the first row; the last row and the gap after the list; the answer and its gap.
        assert_eq!(
            cache.update(&entries, 60, false, &HashSet::new(), None, &HashMap::new()),
            [2, 2, 2]
        );
        let a = texts(&cache.drawn[0].lines);
        assert_eq!(a[0], "2 subagents · 1 working · click one to see its work");
        assert!(a[1].starts_with("  ├ ◐ explore find a"), "{}", a[1]);
        assert!(a[1].ends_with("2 calls · Read f2"), "{}", a[1]);
        assert_eq!(a[1].chars().count(), usize::from(60 - 2 * INSET));
        let b = texts(&cache.drawn[1].lines);
        assert!(b[0].starts_with("  └ ✓ explore find b"), "{}", b[0]);
        assert!(b[0].ends_with("3 calls · 12.3s"), "{}", b[0]);
        // The answer the subagent gave is in its own view, not under its row.
        assert!(!b.iter().any(|l| l.contains("the answer")));

        // A third subagent joins the list: the row that was last no longer ends it.
        let mut more = entries.clone();
        more.insert(2, subagent("c", 0, ToolCallStatus::InProgress));
        assert_eq!(
            cache.update(&more, 60, false, &HashSet::new(), None, &HashMap::new()),
            [2, 1, 2, 2]
        );
        assert!(texts(&cache.drawn[1].lines)[0].starts_with("  ├ ✓"));
        assert!(texts(&cache.drawn[2].lines)[0].ends_with("starting"));

        // A subagent waiting for a free place says so; a working one counts its time.
        let mut waits = subagent("w", 0, ToolCallStatus::Pending);
        let mut works = subagent("r", 2, ToolCallStatus::InProgress);
        if let Entry::Tool { started, took, .. } = &mut works {
            *started = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(65));
            *took = None;
        }
        if let Entry::Tool { took, .. } = &mut waits {
            *took = None;
        }
        let mut c = DrawCache::default();
        c.update(
            &[works, waits],
            70,
            false,
            &HashSet::new(),
            None,
            &HashMap::new(),
        );
        let head = texts(&c.drawn[0].lines);
        assert_eq!(
            head[0],
            "2 subagents · 1 working · 1 waiting · click one to see its work"
        );
        assert!(
            head[1].ends_with("2 calls · 1m 05s · Read f2"),
            "{}",
            head[1]
        );
        let w = texts(&c.drawn[1].lines);
        assert!(w[0].starts_with("  └ ◌ explore find w"), "{}", w[0]);
        assert!(w[0].ends_with(" waiting"), "{}", w[0]);
        assert_eq!(clock(59), "59s");
        assert_eq!(clock(3600 + 5), "60m 05s");

        // A narrow screen cuts the rows rather than wrapping them.
        for width in [24, 12] {
            assert_eq!(
                cache.update(
                    &entries,
                    width,
                    false,
                    &HashSet::new(),
                    None,
                    &HashMap::new()
                ),
                [2, 2, 2]
            );
            for d in &cache.drawn[..2] {
                for l in texts(&d.lines) {
                    assert!(l.chars().count() <= width as usize, "{l:?} at {width}");
                }
            }
        }

        // Ctrl+O lists each one's calls under its row.
        let rows = cache.update(&entries, 60, true, &HashSet::new(), None, &HashMap::new());
        assert_eq!(rows, [4, 5, 2]);
        assert_eq!(texts(&cache.drawn[0].lines)[2], "  │     ⎿ ✓ Read f1");
    }

    #[test]
    fn a_click_on_a_subagents_row_names_its_call_and_nothing_else_does() {
        let entries = vec![
            Entry::Agent("look".into()),
            subagent("a", 1, ToolCallStatus::Completed),
            subagent("b", 1, ToolCallStatus::Completed),
        ];
        let mut cache = DrawCache::default();
        let rows = cache.update(&entries, 40, false, &HashSet::new(), None, &HashMap::new());
        assert_eq!(rows, [2, 2, 2]);
        let a = Some(Target::Subagent("a".into()));
        let b = Some(Target::Subagent("b".into()));
        // The text and its gap, the heading, the two rows, the gap after the list, and the screen below it.
        assert_eq!(
            cache.targets(0, 0, 7),
            [None, None, None, a.clone(), b.clone(), None, None]
        );
        // Scrolled so the screen starts at the first subagent's row.
        assert_eq!(cache.targets(1, 1, 2), [a, b]);
    }

    fn texts(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn an_edit_shows_the_lines_it_changes_instead_of_its_output() {
        let mut e = tool(
            ToolKind::Edit,
            "Edit src/a.rs",
            "Edited src/a.rs (1 replacement).",
            ToolCallStatus::Completed,
        );
        if let Entry::Tool { diff, .. } = &mut e {
            *diff = Some(crate::diff::Change::new(Some("a\nb\nc\n"), "a\nB\nc\n"));
        }
        assert_eq!(
            texts(&tool_lines(&e, false)),
            [
                "• Edit src/a.rs · +1 -1 · 1.2s",
                "  └ 1   a",
                "    2 - b",
                "    2 + B",
                "    3   c"
            ]
        );
        // A long change shows its start until Ctrl+O shows all of it.
        let new: Vec<String> = (1..=30).map(|i| format!("l{i}")).collect();
        if let Entry::Tool { diff, .. } = &mut e {
            *diff = Some(crate::diff::Change::new(None, &new.join("\n")));
        }
        let shown = texts(&tool_lines(&e, false));
        assert_eq!(shown.len(), 1 + DIFF_PREVIEW_LINES + 1);
        assert_eq!(shown.last().unwrap(), "    … 18 more lines");
        assert_eq!(tool_lines(&e, true).len(), 1 + 30);
        // A failed edit changed nothing: its error is shown.
        if let Entry::Tool { status, output, .. } = &mut e {
            *status = ToolCallStatus::Failed;
            *output = "Could not find the text".into();
        }
        assert_eq!(
            texts(&tool_lines(&e, false))[1],
            "  └ Could not find the text"
        );
    }

    #[test]
    fn a_command_is_one_line_with_the_end_of_its_output_under_it() {
        let out: Vec<String> = (1..=15).map(|i| format!("line {i}")).collect();
        let e = tool(
            ToolKind::Execute,
            "ls",
            &out.join("\n"),
            ToolCallStatus::Completed,
        );
        assert_eq!(
            texts(&tool_lines(&e, false)),
            [
                "• $ ls · 1.2s",
                "  └ … 12 earlier lines",
                "    line 13",
                "    line 14",
                "    line 15"
            ]
        );
        assert_eq!(tool_lines(&e, true).len(), 1 + 15);
        // A short output is shown whole, a command with none is its title alone.
        let short = tool(ToolKind::Execute, "ls", "a\nb", ToolCallStatus::Completed);
        assert_eq!(
            texts(&tool_lines(&short, false)),
            ["• $ ls · 1.2s", "  └ a", "    b"]
        );
        let quiet = tool(ToolKind::Execute, "true", "", ToolCallStatus::Completed);
        assert_eq!(texts(&tool_lines(&quiet, false)), ["• $ true · 1.2s"]);
        // Other output shows its start.
        let other = tool(
            ToolKind::Other,
            "Ask docs",
            &out.join("\n"),
            ToolCallStatus::Completed,
        );
        let shown = texts(&tool_lines(&other, false));
        assert_eq!(shown[1], "  └ line 1");
        assert_eq!(shown[4], "    … 12 more lines");
        // Nothing of it sits on a panel.
        let mut cache = DrawCache::default();
        assert_eq!(
            cache.update(&[e], 40, false, &HashSet::new(), None, &HashMap::new()),
            [6]
        );
        assert_eq!(cache.drawn[0].panel, None);
    }

    #[test]
    fn a_preview_spends_its_rows_on_lines_with_something_on_them() {
        let e = tool(
            ToolKind::Execute,
            "cargo test",
            "running 2 tests\n\ntest a ... ok\n\ntest b ... ok\n\nall passed\n\n",
            ToolCallStatus::Completed,
        );
        assert_eq!(
            texts(&tool_lines(&e, false)),
            [
                "• $ cargo test · 1.2s",
                "  └ … 2 earlier lines",
                "    test a ... ok",
                "    test b ... ok",
                "    all passed",
            ]
        );
        // Ctrl+O shows the output as it came, blank lines too.
        assert_eq!(tool_lines(&e, true).len(), 1 + 8);
    }

    #[test]
    fn a_command_said_in_words_is_headed_by_them_with_the_command_under_it() {
        let mut e = tool(
            ToolKind::Execute,
            "gh run view 4757 --log-failed | tail -30",
            "a\nb\nc\nd",
            ToolCallStatus::Completed,
        );
        if let Entry::Tool { about, .. } = &mut e {
            *about = "Showing the failed job's log".into();
        }
        assert_eq!(
            texts(&tool_lines(&e, false)),
            [
                "• Showing the failed job's log · 1.2s",
                "  $ gh run view 4757 --log-failed | tail -30",
                "  └ … 1 earlier lines",
                "    b",
                "    c",
                "    d",
            ]
        );
        // In a group of looking calls, the words stand for the command.
        if let Entry::Tool { looks, .. } = &mut e {
            *looks = true;
        }
        let shown = texts(&explored_lines(&[e], true, false));
        assert_eq!(
            shown[1],
            "  └ Showing the failed job's log · 4 lines · 1.2s"
        );
    }

    #[test]
    fn reading_searching_and_fetching_count_what_they_got() {
        let e = tool(
            ToolKind::Read,
            "Read src/a.rs",
            "fn a() {}\nfn b() {}",
            ToolCallStatus::Completed,
        );
        assert_eq!(
            texts(&tool_lines(&e, false)),
            ["• Read src/a.rs · 2 lines · 1.2s"]
        );
        assert!(texts(&tool_lines(&e, true)).contains(&"    fn b() {}".to_string()));
        let fetch = tool(
            ToolKind::Fetch,
            "Fetch https://example.com",
            "x",
            ToolCallStatus::Completed,
        );
        assert_eq!(
            texts(&tool_lines(&fetch, false)),
            ["• Fetch https://example.com · 1 line · 1.2s"]
        );
        // A failure shows why, at the end of what it said.
        let failed = tool(
            ToolKind::Read,
            "Read x",
            "no such file",
            ToolCallStatus::Failed,
        );
        assert_eq!(
            texts(&tool_lines(&failed, false)),
            ["✗ Read x · 1.2s", "  └ no such file"]
        );
    }

    #[test]
    fn looking_calls_in_a_row_are_one_line_until_clicked() {
        use crate::groups::tests::{call, read};
        let mut entries = vec![
            Entry::Agent("look".into()),
            read("a"),
            Entry::Thought("then the tests".into()),
            call(
                "b",
                ToolKind::Search,
                "Grep fn main",
                ToolCallStatus::InProgress,
            ),
        ];
        let mut cache = DrawCache::default();
        let none = HashSet::new();
        // While one runs, it shows under the line.
        assert_eq!(
            cache.update(&entries, 60, false, &none, None, &HashMap::new()),
            [2, 3]
        );
        assert_eq!(
            texts(&cache.drawn[1].lines),
            [
                "◐ Exploring 1 file, 1 search",
                "  └ ◐ Grep fn main · 1 line · 500ms"
            ]
        );
        // Done: one line, which a click opens and closes.
        if let Entry::Tool { status, .. } = &mut entries[3] {
            *status = ToolCallStatus::Completed;
        }
        assert_eq!(
            cache.update(&entries, 60, false, &none, None, &HashMap::new()),
            [2, 2]
        );
        assert_eq!(
            texts(&cache.drawn[1].lines),
            ["▸ Explored 1 file, 1 search · 1.0s"]
        );
        let key = Target::Toggle("explored:a".into());
        assert_eq!(
            cache.targets(0, 0, 5),
            [None, None, Some(key.clone()), None, None]
        );
        let open = HashSet::from(["explored:a".to_string()]);
        assert_eq!(
            cache.update(&entries, 60, false, &open, None, &HashMap::new()),
            [2, 5]
        );
        assert_eq!(
            texts(&cache.drawn[1].lines),
            [
                "▾ Explored 1 file, 1 search · 1.0s",
                "  └ Read a.rs · 1 line · 500ms",
                "    then the tests",
                "    Grep fn main · 1 line · 500ms"
            ]
        );
        assert_eq!(cache.row_of("explored:a"), Some(2));
        // Ctrl+O shows each call on its own, with its output.
        assert_eq!(
            cache
                .update(&entries, 60, true, &none, None, &HashMap::new())
                .len(),
            4
        );
    }

    #[test]
    fn a_finished_turn_is_one_line_a_click_opens() {
        let entries = crate::groups::tests::turn();
        let mut cache = DrawCache::default();
        let none = HashSet::new();
        // Running, every step shows.
        assert_eq!(
            cache
                .update(&entries, 80, false, &none, Some(true), &HashMap::new())
                .len(),
            9
        );
        // Ended: the message, the steps' line, what was said along the way, the failed call and the error, the
        // answer.
        let rows = cache.update(&entries, 80, false, &none, Some(false), &HashMap::new());
        assert_eq!(rows.len(), 6);
        assert_eq!(
            texts(&cache.drawn[1].lines),
            ["▸ 6 steps · 1 edit, 2 commands, 2 reads, 1 thought"]
        );
        assert_eq!(texts(&cache.drawn[2].lines)[0].trim(), "now the fix");
        assert!(texts(&cache.drawn[3].lines)[0].starts_with("✗ $ cargo test"));
        let key = Some(Target::Toggle("steps:a".into()));
        assert_eq!(cache.targets(0, 0, 6), [None, None, None, None, key, None]);
        // Opened: the line, then each step, the reads together.
        let open = HashSet::from(["steps:a".to_string()]);
        let rows = cache.update(&entries, 80, false, &open, Some(false), &HashMap::new());
        assert_eq!(rows.len(), 10);
        assert!(texts(&cache.drawn[1].lines)[0].starts_with("▾ 6 steps"));
        assert!(texts(&cache.drawn[3].lines)[0].starts_with("▸ Explored 2 files"));
        // Run in this TUI, the turn's time follows, kept by its message's place.
        let took = HashMap::from([(0, Duration::from_secs(72))]);
        cache.update(&entries, 80, false, &none, Some(false), &took);
        assert_eq!(
            texts(&cache.drawn[1].lines),
            ["▸ 6 steps · 1 edit, 2 commands, 2 reads, 1 thought · 1m 12s"]
        );
    }

    #[test]
    fn a_turns_time_is_whole_seconds_minutes_and_hours() {
        assert_eq!(turn_label(Duration::from_millis(45_900)), "45s");
        assert_eq!(turn_label(Duration::from_secs(192)), "3m 12s");
        assert_eq!(turn_label(Duration::from_secs(3900)), "1h 5m");
    }

    #[test]
    fn a_group_clicked_open_keeps_its_first_row_where_it_was() {
        // 100 rows on a 20-row screen; the group starts at row 70 and was clicked on screen row 5.
        assert_eq!(hold(100, 70, 5, 20), 15);
        // It grew by 30 rows below it: the offset grows with them.
        assert_eq!(hold(130, 70, 5, 20), 45);
        // Near the top, it cannot be pushed below where the transcript starts.
        assert_eq!(hold(100, 2, 10, 20), 80);
        // Shorter than the screen: nothing to scroll.
        assert_eq!(hold(10, 3, 3, 20), 0);
    }

    #[test]
    fn cache_use_shows_its_share_of_input() {
        assert_eq!(cache_label(64_000, 81_000), "cache 64k 79%");
        assert_eq!(cache_label(0, 5_000), "cache 0 0%");
        assert_eq!(cache_label(10, 0), "cache 10");
    }

    #[test]
    fn the_cost_shows_cents_and_below() {
        let usd = |amount| codezal_protocol::Cost {
            amount,
            currency: "USD".into(),
        };
        assert_eq!(cost_label(&usd(0.0042)), "$0.004");
        assert_eq!(cost_label(&usd(12.345)), "$12.35");
        let eur = codezal_protocol::Cost {
            amount: 2.0,
            currency: "EUR".into(),
        };
        assert_eq!(cost_label(&eur), "2.00 EUR");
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
        let home = ["HOME", "USERPROFILE"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .find(|h| !h.is_empty())
            .unwrap();
        assert_eq!(home_relative(&format!("{home}/x/y")), "~/x/y");
        assert_eq!(home_relative(&home), "~");
        assert_eq!(
            home_relative(&format!("{home}other")),
            format!("{home}other")
        );
        assert_eq!(home_relative("/opt/x"), "/opt/x");
    }

    #[test]
    fn a_thought_keeps_to_one_row_while_it_streams_and_after() {
        let none = HashSet::new();
        let mut cache = DrawCache::default();
        cache.live = true;
        let mut entries = vec![Entry::User("go".into()), Entry::Thought("Looking".into())];
        let draw = |cache: &mut DrawCache, entries: &[Entry]| {
            let rows = cache.update(entries, 40, false, &none, None, &HashMap::new());
            (rows[1], texts(&cache.drawn[1].lines))
        };
        assert_eq!(
            draw(&mut cache, &entries),
            (2, vec!["◐ Thinking…".to_string()])
        );
        entries[1] = Entry::Thought(
            "Looking at the code that draws the transcript. It is long and wraps.\n\nMore".into(),
        );
        let (rows, lines) = draw(&mut cache, &entries);
        assert_eq!(rows, 2, "one row and the gap, however long the thought");
        assert_eq!(lines, ["◐ Thinking: It is long and wraps."]);
        // Done, with nothing after it: the same one row, named by its first sentence and cut to the width.
        cache.live = false;
        let (rows, lines) = draw(&mut cache, &entries);
        assert_eq!(rows, 2);
        assert_eq!(lines, ["▸ Thought: Looking at the code that d…"]);
        assert_eq!(
            cache.targets(1, 0, 1)[0],
            Some(Target::Toggle("thought:@1".into()))
        );
    }

    #[test]
    fn a_thought_that_ends_before_a_sentence_does_not_stay_thinking() {
        let none = HashSet::new();
        let mut cache = DrawCache::default();
        cache.live = true;
        let mut entries = vec![Entry::User("go".into()), Entry::Thought("Looking".into())];
        cache.update(&entries, 40, false, &none, None, &HashMap::new());
        assert_eq!(texts(&cache.drawn[1].lines), ["◐ Thinking…"]);
        // A call comes after it: the thought is done, though its text and its (missing) heading are the same.
        entries.push(Entry::Agent("Done".into()));
        cache.update(&entries, 40, false, &none, None, &HashMap::new());
        assert_eq!(texts(&cache.drawn[1].lines), ["▸ Thought: Looking"]);
    }

    #[test]
    fn a_click_or_ctrl_t_shows_a_thought_whole() {
        let entries = vec![
            Entry::User("go".into()),
            Entry::Thought("First.\nSecond line.".into()),
        ];
        let mut cache = DrawCache::default();
        let none = HashSet::new();
        let clicked = HashSet::from(["thought:@1".to_string()]);
        let draw = |cache: &mut DrawCache, open: &HashSet<String>, flat: bool| {
            cache.update(&entries, 40, flat, open, None, &HashMap::new());
            texts(&cache.drawn[1].lines)
        };
        assert_eq!(draw(&mut cache, &none, false), ["▸ Thought: First."]);
        assert_eq!(
            draw(&mut cache, &clicked, false),
            ["First.", "Second line."]
        );
        // Ctrl+T shows them all whole, and a click then puts one back on its line.
        cache.thoughts = true;
        assert_eq!(draw(&mut cache, &none, false), ["First.", "Second line."]);
        assert_eq!(draw(&mut cache, &clicked, false), ["▸ Thought: First."]);
        // Ctrl+O shows everything whole.
        cache.thoughts = false;
        assert_eq!(draw(&mut cache, &none, true), ["First.", "Second line."]);
    }

    #[test]
    fn the_line_over_the_input_says_what_the_turn_does() {
        use crate::groups::tests::call;
        let mut entries = vec![
            Entry::User("old".into()),
            call("a", ToolKind::Read, "Read a.rs", ToolCallStatus::InProgress),
            Entry::User("go".into()),
        ];
        // An earlier turn's call does not count.
        assert_eq!(doing(&entries, false), "Working");
        entries.push(Entry::Thought("hm".into()));
        assert_eq!(doing(&entries, false), "Thinking");
        entries.push(Entry::Agent("so".into()));
        assert_eq!(doing(&entries, false), "Writing");
        entries.push(call(
            "b",
            ToolKind::Execute,
            "cargo test\n--quiet",
            ToolCallStatus::InProgress,
        ));
        assert_eq!(doing(&entries, false), "Running cargo test");
        entries.push(Entry::Thought("while it runs".into()));
        assert_eq!(doing(&entries, false), "Running cargo test");
        // A command the model said what it does for reads as that.
        if let Entry::Tool { about, .. } = &mut entries[5] {
            *about = "Running the tests".into();
        }
        assert_eq!(doing(&entries, false), "Running the tests");
        entries[5] = call("c", ToolKind::Read, "Read b.rs", ToolCallStatus::Pending);
        assert_eq!(doing(&entries, false), "Read b.rs");
        assert_eq!(doing(&entries, true), "Waiting for your answer");
        let mut sub = call("s", ToolKind::Other, "explore", ToolCallStatus::InProgress);
        if let Entry::Tool { subagent, .. } = &mut sub {
            *subagent = true;
        }
        let entries = vec![Entry::User("go".into()), sub.clone(), sub];
        assert_eq!(doing(&entries, false), "Waiting for 2 subagents");
    }

    #[test]
    fn the_scrollbar_shows_where_the_screen_is_in_the_text() {
        let column = |total, up| {
            let area = Rect::new(0, 0, 3, 4);
            let mut buf = Buffer::empty(area);
            draw_scrollbar(&mut buf, area, total, up);
            (0..4)
                .map(|y| buf[(2, y)].symbol().to_string())
                .collect::<String>()
        };
        // Text that fits has none.
        assert_eq!(column(4, 0), "    ");
        // At the bottom, the thumb is at the bottom; scrolled to the top, at the top; a thumb is as long as the
        // screen is of the text.
        assert_eq!(column(8, 0), "││┃┃");
        assert_eq!(column(8, 4), "┃┃││");
        assert_eq!(column(8, 2), "│┃┃│");
        assert_eq!(column(100, 0), "│││┃");
        // An offset past the top draws as the top.
        assert_eq!(column(8, 50), "┃┃││");
    }
}
