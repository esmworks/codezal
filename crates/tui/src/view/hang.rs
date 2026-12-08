//! Lines of tool calls laid out for the width of the screen. The terminal's own wrapping would start a long
//! command's second row at the left edge, under the marks that say what the line is; here it starts under the
//! text it continues. A preview row, a glimpse of the output, keeps to one row instead.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

/// `line` in rows of at most `width` columns. Rows after the first start under the text after the line's marks:
/// its leading spans with no letter or digit in them, as `• ` or `  └ `. A row breaks at its last space when it
/// has one and anywhere when it has none.
pub(super) fn hang(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    if line.width() <= width || width == 0 {
        return vec![line];
    }
    let marks = line
        .spans
        .iter()
        .take_while(|s| !s.content.chars().any(char::is_alphanumeric))
        .count();
    let Some((mark_spans, text_spans)) = line.spans.split_at_checked(marks) else {
        return vec![line];
    };
    // Marks wider than half the screen would leave the text too little room; it then starts at the edge.
    let lead: usize = mark_spans.iter().map(Span::width).sum();
    let lead = if lead * 2 > width { 0 } else { lead };
    let cells: Vec<(char, Style)> = text_spans
        .iter()
        .flat_map(|s| s.content.chars().map(move |c| (c, s.style)))
        .collect();
    let mut rows = Vec::new();
    let mut first = Some(mark_spans.to_vec());
    let mut at = 0;
    while at < cells.len() {
        let room = (width - lead).max(1);
        let Some(rest) = cells.get(at..) else {
            break;
        };
        let end = row_end(rest, room) + at;
        let Some(chunk) = cells.get(at..end) else {
            break;
        };
        let mut spans = first
            .take()
            .unwrap_or_else(|| vec![Span::raw(" ".repeat(lead))]);
        spans.extend(styled(chunk));
        rows.push(Line::from(spans).style(line.style));
        at = end;
        // The space a row broke at goes with neither row.
        if cells.get(at).is_some_and(|(c, _)| *c == ' ') {
            at += 1;
        }
    }
    rows
}

/// `line` in one row of at most `width` columns, ending in an ellipsis when it was cut.
pub(super) fn one_row(line: Line<'static>, width: usize) -> Line<'static> {
    if line.width() <= width || width == 0 {
        return line;
    }
    let mut room = width - 1;
    let mut spans = Vec::new();
    for s in line.spans {
        let n = s.width();
        if n <= room {
            room -= n;
            spans.push(s);
            continue;
        }
        let kept: String = s
            .content
            .chars()
            .scan(0, |used, c| {
                *used += c.width().unwrap_or(0);
                (*used <= room).then_some(c)
            })
            .collect();
        spans.push(Span::styled(format!("{kept}…"), s.style));
        return Line::from(spans).style(line.style);
    }
    Line::from(spans).style(line.style)
}

/// How many of `cells` go on a row of `room` columns: up to its last space when the rest does not fit, at least
/// one so a row always moves on.
fn row_end(cells: &[(char, Style)], room: usize) -> usize {
    let mut used = 0;
    let mut space = None;
    for (i, (c, _)) in cells.iter().enumerate() {
        let w = c.width().unwrap_or(0);
        if used + w > room {
            return space.filter(|s| *s > 0).unwrap_or(i.max(1));
        }
        if *c == ' ' {
            space = Some(i);
        }
        used += w;
    }
    cells.len()
}

/// `cells` as spans, one for each run of the same style.
fn styled(cells: &[(char, Style)]) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (c, style) in cells {
        match spans.last_mut() {
            Some(s) if s.style == *style => s.content.to_mut().push(*c),
            _ => spans.push(Span::styled(c.to_string(), *style)),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn a_long_line_goes_on_under_its_text_not_its_marks() {
        let line = Line::from(vec![
            Span::raw("• "),
            Span::raw("$ git worktree remove one && git branch -d two"),
        ]);
        assert_eq!(
            texts(&hang(line, 24)),
            ["• $ git worktree remove", "  one && git branch -d", "  two"]
        );
        // Output under a call keeps under its own start too.
        let line = Line::from(vec![Span::raw("    "), Span::raw("abcdefghijklmnop")]);
        assert_eq!(
            texts(&hang(line, 10)),
            ["    abcdef", "    ghijkl", "    mnop"]
        );
        // A line that fits is left as it is.
        let line = Line::from(vec![Span::raw("• "), Span::raw("ls")]);
        assert_eq!(texts(&hang(line, 10)), ["• ls"]);
    }

    #[test]
    fn a_preview_row_is_cut_to_one_row() {
        let line = Line::from(vec![
            Span::raw("    "),
            Span::raw("42: pub struct Steer {;48: pub"),
        ]);
        assert_eq!(texts(&[one_row(line, 16)]), ["    42: pub str…"]);
        let line = Line::from(vec![Span::raw("    "), Span::raw("short")]);
        assert_eq!(texts(&[one_row(line, 16)]), ["    short"]);
    }
}
