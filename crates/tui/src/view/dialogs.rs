//! What is drawn over the transcript to choose or answer: the command list, the pickers, a question, and a
//! question to allow a call.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};
use ratatui::Frame;

use super::{cut, cut_line};
use crate::markdown::clean;
use crate::theme::{current as theme, fg};

/// The command list, on a panel just above the input: the name with what it takes, then what it does. The
/// selected row is marked; a count shows when more rows than fit match.
pub(super) fn draw_menu(
    buf: &mut Buffer,
    main: Rect,
    input: Rect,
    items: &[crate::slash::Item],
    selected: usize,
    first: usize,
) {
    let selected = selected.min(items.len() - 1);
    let first = crate::slash::window(first, selected, items.len());
    let shown = crate::slash::VISIBLE.min(items.len());
    let more = items.len() > shown;
    let rows = (shown + usize::from(more)) as u16;
    let height = rows.min(input.y.saturating_sub(main.y));
    if height == 0 {
        return;
    }
    let area = Rect::new(input.x, input.y - height, input.width, height);
    let label = |i: &crate::slash::Item| match &i.args {
        Some(a) => format!("{}{} {a}", i.sigil, i.name),
        None => format!("{}{}", i.sigil, i.name),
    };
    // A path is shown as long as the row allows; a command's name and what it takes leave room for what it does,
    // up to half a wide row so a long MCP prompt's arguments are not cut where there is room for them.
    let widest = if items.iter().any(|i| i.sigil == '@') {
        (input.width as usize).saturating_sub(6).max(12)
    } else {
        (input.width as usize / 2).clamp(32, 48)
    };
    let column = items
        .iter()
        .map(|i| label(i).chars().count())
        .max()
        .unwrap_or(0)
        .clamp(12, widest);
    let p = theme();
    let dim = fg(theme().dim);
    let mut lines: Vec<Line<'static>> = items
        .iter()
        .skip(first)
        .take(shown)
        .enumerate()
        .map(|(row, item)| {
            let on = first + row == selected;
            let bg = if on { p.user } else { p.panel };
            let name = Style::default().bg(bg);
            let name = if on {
                name.add_modifier(Modifier::BOLD)
            } else {
                name
            };
            Line::from(vec![
                Span::styled(if on { " › " } else { "   " }, name),
                Span::styled(format!("{:<column$}", cut(&label(item), column)), name),
                Span::styled(format!("  {}", item.description), dim.bg(bg)),
            ])
        })
        .collect();
    if more {
        lines.push(Line::styled(
            format!("   ({}/{})", selected + 1, items.len()),
            dim,
        ));
    }
    let skip = lines.len().saturating_sub(height as usize);
    Clear.render(area, buf);
    // The panel and the selected row fill the full width, not just their text.
    buf.set_style(area, Style::default().bg(p.panel));
    if let Some(y) = (selected - first).checked_sub(skip) {
        let row = Rect::new(area.x, area.y + y as u16, area.width, 1);
        buf.set_style(row, Style::default().bg(p.user));
    }
    Paragraph::new(lines.split_off(skip)).render(area, buf);
}

/// The picker on top of the stack, in a window a quarter of the way down the screen: the path of pickers that
/// led to it, a search line, the list with group names, and a last line with an error, a question or the keys.
pub(super) fn draw_picker(
    f: &mut Frame,
    area: Rect,
    stack: &[crate::picker::Screen],
    rows_drawn: &std::cell::Cell<usize>,
) {
    use crate::picker::{Kind, Line as L, Listing};
    let Some(s) = stack.last() else {
        return;
    };
    let p = theme();
    let dim = fg(theme().dim);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let shown = s.shown();
    let lines = s.lines(&shown);
    // Borders, the search line and the gap under it, and the last line.
    let chrome = 5usize;
    let room = (area.height as usize * 7 / 10)
        .saturating_sub(chrome)
        .max(3);
    let list_rows = if s.is_field() {
        s.prompt.len().max(1)
    } else {
        lines.len().clamp(1, room)
    };
    rows_drawn.set(list_rows);
    let width = area.width.saturating_sub(4).min(84);
    let height = ((list_rows + chrome) as u16).min(area.height);
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height / 4).min(area.height - height);
    let rect = Rect::new(x, y, width, height);

    let path: Vec<&str> = stack.iter().map(|s| s.title.as_str()).collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(dim)
        .title(Span::styled(format!(" {} ", path.join(" › ")), bold))
        .title(Line::styled(" esc ", dim).right_aligned());
    let inner = block.inner(rect);
    Clear.render(rect, f.buffer_mut());
    block.render(rect, f.buffer_mut());
    if inner.height < 4 || inner.width < 4 {
        return;
    }

    let search = Rect::new(inner.x + 1, inner.y, inner.width - 2, 1);
    if s.is_field() {
        draw_key_field(f, inner, s);
        return;
    }
    if s.query.is_empty() {
        Paragraph::new(Line::styled("Type to search", dim)).render(search, f.buffer_mut());
    } else {
        Paragraph::new(s.query.clone()).render(search, f.buffer_mut());
    }
    let typed = s.query.chars().count() as u16;
    f.set_cursor_position(Position::new(
        search.x + typed.min(search.width.saturating_sub(1)),
        search.y,
    ));

    let list = Rect::new(
        inner.x,
        inner.y + 2,
        inner.width,
        (inner.height - 3).min(list_rows as u16),
    );
    let selected = shown.get(s.selected).copied();
    if lines.is_empty() {
        let empty = if s.kind == Kind::Model && !s.query.trim().is_empty() {
            format!(
                "nothing matches · Enter uses “{}” as the model id",
                s.query.trim()
            )
        } else if s.loading {
            "loading…".into()
        } else if !s.query.is_empty() {
            "nothing matches".into()
        } else if s.kind
            == (Kind::Sessions {
                list: Listing::Folder,
            })
        {
            "no sessions in this folder · Tab lists all folders".into()
        } else if s.kind
            == (Kind::Sessions {
                list: Listing::Archived,
            })
        {
            "nothing archived · Ctrl+A in the other lists archives a session".into()
        } else if s.kind == Kind::Model {
            "no models listed · type a model id and press Enter".into()
        } else if s.kind == Kind::Rewind {
            "no message of yours to go back to".into()
        } else if s.kind == Kind::Branch {
            "no message of yours to branch at".into()
        } else {
            "nothing here yet".into()
        };
        Paragraph::new(Line::styled(
            cut(&format!("  {empty}"), list.width as usize),
            dim,
        ))
        .render(list, f.buffer_mut());
    }
    let first = s.scroll(list.height as usize);
    for (n, line) in lines
        .iter()
        .skip(first)
        .take(list.height as usize)
        .enumerate()
    {
        let row = Rect::new(list.x, list.y + n as u16, list.width, 1);
        let text = match *line {
            L::Group(i) => Line::styled(
                format!(" {}", s.rows.get(i).map_or("", |r| r.group.as_str())),
                bold.fg(theme().accent),
            ),
            L::Row(i) => {
                let Some(r) = s.rows.get(i) else {
                    continue;
                };
                if selected == Some(i) {
                    f.buffer_mut().set_style(row, Style::default().bg(p.user));
                }
                let doomed = s.confirm.as_deref() == Some(r.id.as_str());
                let title_style = if doomed {
                    fg(theme().error).add_modifier(Modifier::BOLD)
                } else if selected == Some(i) {
                    bold
                } else {
                    Style::default()
                };
                let mark = if r.current { " ● " } else { "   " };
                let width = row.width as usize;
                let detail = r.detail.chars().count();
                let title = cut(&r.title, width.saturating_sub(3 + detail + 2));
                let pad = width.saturating_sub(3 + title.chars().count() + detail + 1);
                Line::from(vec![
                    Span::styled(mark, fg(theme().success)),
                    Span::styled(title, title_style),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(r.detail.clone(), dim),
                ])
            }
        };
        Paragraph::new(text).render(row, f.buffer_mut());
    }

    let last = Rect::new(inner.x + 1, inner.y + inner.height - 1, inner.width - 2, 1);
    let line = if let Some(note) = &s.note {
        Line::styled(cut(note, last.width as usize), fg(theme().error))
    } else if s.confirm.is_some() {
        let what = match s.kind {
            Kind::Providers if s.selected_row().is_some_and(|r| r.removes) => {
                "removes this provider and its key"
            }
            Kind::Providers => "forgets the saved key",
            Kind::Jobs if s.confirm.as_deref() == Some(crate::jobs::ALARM_ROW) => {
                "takes back the alarm"
            }
            Kind::Jobs => "stops this command and what it started",
            _ => "deletes this session for good",
        };
        Line::styled(
            format!("Ctrl+D again {what} · any other key keeps it"),
            fg(theme().error),
        )
    } else if let Some(info) = &s.info {
        Line::styled(cut(info, last.width as usize), fg(theme().warning))
    } else {
        let mut hints = s.hints();
        if shown.len() > list.height as usize {
            hints = format!("{}/{} · {hints}", s.selected + 1, shown.len());
        }
        Line::styled(hints, dim)
    };
    Paragraph::new(line).render(last, f.buffer_mut());
}

/// The key field: the key as dots, never as itself, so neither the screen nor a drag-copy of it holds the key.
/// `text` in lines of at most `width` characters, broken between words where it can be.
pub(super) fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let mut word = word.to_string();
            loop {
                let have = line.chars().count();
                let need = word.chars().count() + usize::from(have > 0);
                if have + need <= width {
                    if have > 0 {
                        line.push(' ');
                    }
                    line.push_str(&word);
                    break;
                }
                if have > 0 {
                    lines.push(std::mem::take(&mut line));
                    continue;
                }
                // A word longer than a line is cut where the line ends.
                let head: String = word.chars().take(width).collect();
                word = word.chars().skip(width).collect();
                lines.push(head);
                if word.is_empty() {
                    break;
                }
            }
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// The model's question on screen: a window in the middle with the question, its numbered choices and what each
/// means, and the row for the person's own answer, which becomes a field to type in.
pub(super) fn draw_question(f: &mut Frame, area: Rect, asked: &crate::app::Asked) {
    let form = &asked.form;
    let Some(q) = form.question() else {
        return;
    };
    let dim = fg(theme().dim);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let width = area.width.saturating_sub(4).min(84);
    let text_width = width.saturating_sub(4) as usize;
    let mut question = wrap_words(&q.question, text_width);
    question.truncate(6);
    let rows = q.options.len() + 1;
    // Borders, the question, a gap, the rows, a gap and the keys.
    let height = ((question.len() + rows + 5) as u16).min(area.height);
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height / 4).min(area.height - height);
    let rect = Rect::new(x, y, width, height);

    let mut title = q.header.clone().unwrap_or_else(|| "Question".into());
    if form.questions.len() > 1 {
        title = format!("{title} · {} of {}", form.at + 1, form.questions.len());
    }
    if asked.asked_by_subagent() {
        title.push_str(" · subagent");
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(fg(theme().permission))
        .title(Span::styled(format!(" {title} "), bold))
        .title(Line::styled(" esc ", dim).right_aligned());
    let inner = block.inner(rect);
    Clear.render(rect, f.buffer_mut());
    block.render(rect, f.buffer_mut());
    if inner.height < 3 || inner.width < 8 {
        return;
    }
    let body = Rect::new(inner.x + 1, inner.y, inner.width - 2, inner.height);
    let mut lines: Vec<Line> = question
        .into_iter()
        .map(|l| Line::styled(l, bold))
        .collect();
    lines.push(Line::raw(""));
    let first_row = lines.len();
    let row_width = body.width as usize;
    let mut cursor = None;
    for i in 0..rows {
        let selected = form.selected == i;
        let pointer = if selected { "› " } else { "  " };
        let mark = match (q.multiple, i < q.options.len()) {
            (true, true) if form.chosen.get(i) == Some(&true) => "[x] ",
            (true, true) => "[ ] ",
            _ => "",
        };
        let number = format!("{}. ", i + 1);
        let lead = format!("{pointer}{mark}{number}");
        let label_style = if selected { bold } else { Style::default() };
        let line = match q.options.get(i) {
            Some(o) => {
                let mut spans = vec![
                    Span::styled(lead, fg(theme().accent)),
                    Span::styled(o.label.clone(), label_style),
                ];
                if let Some(d) = &o.description {
                    spans.push(Span::styled(format!("  {d}"), dim));
                }
                cut_line(spans, row_width)
            }
            None if form.typing || !form.text.is_empty() => {
                let room = row_width.saturating_sub(lead.chars().count() + 1);
                // The end of what is typed, when it is longer than the row.
                let skip = form.text.chars().count().saturating_sub(room);
                let shown: String = form.text.chars().skip(skip).collect();
                if form.typing {
                    cursor = Some((lead.chars().count() + shown.chars().count()) as u16);
                }
                Line::from(vec![
                    Span::styled(lead, fg(theme().accent)),
                    Span::raw(shown),
                ])
            }
            None => Line::from(vec![
                Span::styled(lead, fg(theme().accent)),
                Span::styled("Type your own answer…", dim),
            ]),
        };
        lines.push(line);
    }
    let selected_row = body.y + (first_row + form.selected) as u16;
    if selected_row < body.y + body.height {
        f.buffer_mut().set_style(
            Rect::new(inner.x, selected_row, inner.width, 1),
            Style::default().bg(theme().user),
        );
    }
    Paragraph::new(lines).render(body, f.buffer_mut());
    let hints = Rect::new(body.x, inner.y + inner.height - 1, body.width, 1);
    Paragraph::new(Line::styled(cut(&form.hints(), row_width), dim)).render(hints, f.buffer_mut());
    if let Some(col) = cursor {
        if selected_row < body.y + body.height {
            f.set_cursor_position(Position::new(
                body.x + col.min(body.width.saturating_sub(1)),
                selected_row,
            ));
        }
    }
}

fn draw_key_field(f: &mut Frame, inner: Rect, s: &crate::picker::Screen) {
    let dim = fg(theme().dim);
    let field = Rect::new(inner.x + 1, inner.y, inner.width - 2, 1);
    use crate::picker::{Kind, Step};
    let typed = s.secret.chars().count();
    let (label, empty) = match s.kind {
        Kind::Field(Step::Address) => ("Address  ", "such as https://api.example.com/v1"),
        Kind::Field(Step::Name) => ("Name  ", "as the lists show it"),
        Kind::Field(_) => ("API key  ", "leave it empty if it needs none"),
        _ => ("API key  ", "paste or type it here"),
    };
    let count = if typed > 0 && s.hides() {
        format!("  {typed} characters")
    } else {
        String::new()
    };
    let room = (field.width as usize).saturating_sub(label.len() + count.len() + 1);
    // A key is shown as dots; an address or a name as typed, its end in view.
    let dots: String = if s.hides() {
        "•".repeat(typed.min(room))
    } else {
        s.secret.chars().skip(typed.saturating_sub(room)).collect()
    };
    let mut spans = vec![Span::styled(label, dim)];
    if typed == 0 {
        spans.push(Span::styled(empty, dim));
    } else {
        spans.push(Span::raw(dots.clone()));
        spans.push(Span::styled(count, dim));
    }
    Paragraph::new(Line::from(spans)).render(field, f.buffer_mut());
    if !s.loading {
        let at = (label.len() + dots.chars().count()) as u16;
        f.set_cursor_position(Position::new(
            field.x + at.min(field.width.saturating_sub(1)),
            field.y,
        ));
    }
    for (n, line) in s.prompt.iter().enumerate() {
        let y = inner.y + 2 + n as u16;
        if y >= inner.y + inner.height - 1 {
            break;
        }
        let row = Rect::new(inner.x + 1, y, inner.width - 2, 1);
        Paragraph::new(Line::styled(cut(line, row.width as usize), dim))
            .render(row, f.buffer_mut());
    }
    let last = Rect::new(inner.x + 1, inner.y + inner.height - 1, inner.width - 2, 1);
    let line = if let Some(note) = &s.note {
        Line::styled(cut(note, last.width as usize), fg(theme().error))
    } else if let Some(info) = &s.info {
        Line::styled(cut(info, last.width as usize), fg(theme().warning))
    } else {
        Line::styled(s.hints(), dim)
    };
    Paragraph::new(line).render(last, f.buffer_mut());
}

/// The keys under a permission question. The "always" option names what it would allow (`git push *`), which
/// is not always the whole tool, and is left out when the agent offers none.
/// A question to allow a call, in `width` columns and at most `room` rows: the question, what it is about (a
/// command with all of its lines, cut with a note when longer than there is room for), why it is asked when the
/// agent says, the answers numbered with the chosen one marked, and the keys.
pub(super) fn permission_lines(
    p: &crate::app::Permission,
    width: u16,
    room: usize,
) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    let width = width.max(8) as usize;
    let choices = p.choices();
    let why: Vec<String> = p
        .reason()
        .map(|r| wrap_columns(&format!("Why: {}", clean(&r).trim()), width - 2))
        .unwrap_or_default();
    // The question, a gap, a gap after the subject, why, the answers, a gap and the keys.
    let fixed = 5 + why.len() + choices.len();
    let mut lines = vec![
        Line::styled(p.question(), Style::default().add_modifier(Modifier::BOLD)),
        Line::raw(""),
    ];
    let subject: Vec<String> = clean(&p.subject())
        .lines()
        .flat_map(|l| wrap_columns(l, width - 2))
        .collect();
    let shown = room.saturating_sub(fixed).max(1);
    if subject.len() > shown {
        let more = subject.len() - (shown - 1).max(1);
        for l in subject.iter().take((shown - 1).max(1)) {
            lines.push(Line::raw(format!("  {l}")));
        }
        lines.push(Line::styled(format!("  … {more} more lines"), dim));
    } else {
        lines.extend(subject.iter().map(|l| Line::raw(format!("  {l}"))));
    }
    lines.extend(why.iter().map(|l| Line::styled(format!("  {l}"), dim)));
    lines.push(Line::raw(""));
    for (i, (label, _)) in choices.iter().enumerate() {
        let line = format!("{}. {label}", i + 1);
        lines.push(if i == p.selected {
            Line::from(vec![
                Span::styled("❯ ", fg(theme().permission)),
                Span::styled(line, fg(theme().permission).add_modifier(Modifier::BOLD)),
            ])
        } else {
            Line::raw(format!("  {line}"))
        });
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        format!("↑↓ choose · Enter answer · 1-{} · Esc no", choices.len()),
        dim,
    ));
    lines
}

/// A line cut into rows of at most `width` columns, at spaces where it can be and inside a word longer than a row,
/// for text whose rows must be counted before it is drawn.
fn wrap_columns(line: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    // The row being filled; it joins `rows` when the next word starts a new one.
    let mut row = String::new();
    for word in line.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        let used = row.chars().count();
        if used > 0 && used + 1 + word.len() <= width {
            row.push(' ');
        } else if used > 0 {
            rows.push(std::mem::take(&mut row));
        }
        while word.len() > width {
            let rest = word.split_off(width);
            row.extend(word.iter());
            rows.push(std::mem::take(&mut row));
            word = rest;
        }
        row.extend(word.iter());
    }
    rows.push(row);
    rows
}
