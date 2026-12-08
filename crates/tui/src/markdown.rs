//! Turns text into lines a terminal can draw: control characters removed and, for the agent's answers, Markdown
//! drawn with styles instead of shown as raw `**` and backticks.

use std::collections::HashMap;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

const TAB_STOP: usize = 4;
const OPTIONS: Options = Options::ENABLE_STRIKETHROUGH
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_TABLES);

/// A plan from plan mode, which the model gives between `<proposed_plan>` and `</proposed_plan>` lines, drawn
/// under a "Plan" heading rather than with the tags, which Markdown would show as they are and which would make
/// the list in between one block of raw text.
pub fn plan_heading(text: &str) -> String {
    if !text.contains("proposed_plan>") {
        return text.to_string();
    }
    text.split_inclusive('\n')
        .map(|line| match line.trim() {
            "<proposed_plan>" => "\n**Plan**\n\n",
            "</proposed_plan>" => "\n",
            _ => line,
        })
        .collect()
}

/// Expands tabs and drops escape sequences and other control characters. The terminal acts on them instead of
/// drawing them: a tab moves the cursor past cells ratatui thinks it filled, leaving old text on screen, and
/// colour codes from command output do the same.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut col = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => {
                out.push('\n');
                col = 0;
            }
            '\t' => {
                let n = TAB_STOP - col % TAB_STOP;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            '\u{1b}' => skip_escape(&mut chars),
            c if c.is_control() => {}
            c => {
                out.push(c);
                col += 1;
            }
        }
    }
    out
}

/// Skips the rest of an escape sequence: CSI (`ESC [` … final byte), OSC (`ESC ]` … BEL or `ESC \`), or a
/// two-character one.
fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.next() {
        Some('[') => {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
        Some(']') => {
            while let Some(c) = chars.next() {
                if c == '\u{7}' {
                    break;
                }
                if c == '\u{1b}' {
                    chars.next_if_eq(&'\\');
                    break;
                }
            }
        }
        _ => {}
    }
}

/// Lines of `text` drawn as plain text with `style`, after [`clean`].
pub fn plain(text: &str, style: Style) -> Vec<Line<'static>> {
    clean(text)
        .lines()
        .map(|l| Line::styled(l.to_string(), style))
        .collect()
}

struct Renderer {
    lines: Vec<Line<'static>>,
    spans: Vec<Span<'static>>,
    styles: Vec<Style>,
    /// One entry per open list: the next number for an ordered list.
    lists: Vec<Option<u64>>,
    quote: usize,
    in_code: bool,
    /// The fenced code block being read, drawn once it ends.
    code: Option<Code>,
    link: Option<String>,
    /// The last block was a paragraph, so a list that follows belongs under it.
    after_paragraph: bool,
    table: Option<Table>,
    /// The marker of the item just begun, while nothing else is on its line yet.
    marker: Option<String>,
}

/// A fenced code block being read: its language as the fence names it, whether its closing fence has come, and
/// its text.
struct Code {
    lang: String,
    closed: bool,
    text: String,
}

/// A table being read: its cells' text, drawn with borders once it ends.
struct Table {
    align: Vec<Alignment>,
    rows: Vec<Vec<Vec<Span<'static>>>>,
    row: Vec<Vec<Span<'static>>>,
}

impl Table {
    fn lines(self) -> Vec<Line<'static>> {
        let border = crate::theme::fg(crate::theme::current().dim);
        let cols = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        let width = |c: &[Span<'_>]| c.iter().map(Span::width).sum::<usize>();
        let widths: Vec<usize> = (0..cols)
            .map(|i| {
                self.rows
                    .iter()
                    .filter_map(|r| r.get(i))
                    .map(|c| width(c))
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let rule = |l: &str, m: &str, r: &str| {
            let mid: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
            Line::styled(format!("{l}{}{r}", mid.join(m)), border)
        };
        let mut lines = vec![rule("┌", "┬", "┐")];
        let last = self.rows.len().saturating_sub(1);
        for (n, row) in self.rows.into_iter().enumerate() {
            let mut spans = vec![Span::styled("│", border)];
            for (i, w) in widths.iter().enumerate() {
                let cell = row.get(i).cloned().unwrap_or_default();
                let room = w - width(&cell);
                let (before, after) = match self.align.get(i) {
                    Some(Alignment::Right) => (room, 0),
                    Some(Alignment::Center) => (room / 2, room - room / 2),
                    _ => (0, room),
                };
                spans.push(Span::raw(" ".repeat(before + 1)));
                if n == 0 {
                    spans.extend(cell.into_iter().map(|s| {
                        let style = s.style.add_modifier(Modifier::BOLD);
                        s.style(style)
                    }));
                } else {
                    spans.extend(cell);
                }
                spans.push(Span::raw(" ".repeat(after + 1)));
                spans.push(Span::styled("│", border));
            }
            lines.push(Line::from(spans));
            if n < last {
                lines.push(rule("├", "┼", "┤"));
            }
        }
        lines.push(rule("└", "┴", "┘"));
        lines
    }
}

impl Renderer {
    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_default()
    }

    fn push_style(&mut self, f: impl FnOnce(Style) -> Style) {
        let s = f(self.style());
        self.styles.push(s);
    }

    fn text(&mut self, t: &str, style: Style) {
        if !t.is_empty() {
            self.spans.push(Span::styled(t.to_string(), style));
        }
    }

    /// Whether the line holds only the marker of the item just begun.
    fn bare_marker(&self) -> bool {
        matches!((self.spans.as_slice(), &self.marker), ([only], Some(m)) if only.content == m.as_str())
    }

    fn flush(&mut self) {
        if self.spans.is_empty() {
            return;
        }
        let mut spans = Vec::new();
        if self.quote > 0 {
            spans.push(Span::styled(
                "│ ".repeat(self.quote),
                crate::theme::fg(crate::theme::current().dim),
            ));
        }
        spans.append(&mut self.spans);
        self.lines.push(Line::from(spans));
    }

    /// The lines of a fenced code block, indented: coloured by its language once its closing fence has come, and
    /// before that, or in a language without colours, in the plain code colour. A block still arriving is not
    /// coloured, as colouring it again for every piece that arrives would take ever longer; once closed it is
    /// coloured once and kept with the rest of its answer.
    fn code_lines(&mut self, c: Code, plain: Style, theme: &str) {
        let coloured = if c.closed {
            crate::highlight::highlight(&c.lang, &c.text, theme)
        } else {
            None
        };
        match coloured {
            Some(lines) => {
                for spans in lines {
                    self.spans.push(Span::raw("  "));
                    self.spans.extend(spans);
                    self.flush();
                }
            }
            None => {
                for l in c.text.lines() {
                    self.text(&format!("  {l}"), plain);
                    self.flush();
                }
            }
        }
    }

    /// Ends the current block with one empty line, unless one is already there.
    fn gap(&mut self) {
        self.flush();
        if self.lists.is_empty() && self.lines.last().is_some_and(|l| l.width() > 0) {
            self.lines.push(Line::default());
        }
    }
}

/// Draws Markdown. Soft line breaks are kept as breaks: models write line by line and expect it to look that way.
/// Tables are left as their source text, which reads well in a fixed-width font.
pub fn render(text: &str) -> Vec<Line<'static>> {
    let text = plan_heading(&clean(text));
    let text = trim_partial_fence(&text);
    let mut r = Renderer {
        lines: Vec::new(),
        spans: Vec::new(),
        styles: Vec::new(),
        lists: Vec::new(),
        quote: 0,
        in_code: false,
        code: None,
        link: None,
        after_paragraph: false,
        table: None,
        marker: None,
    };
    let theme = crate::theme::current();
    let code = crate::theme::fg(theme.code);
    let dim = crate::theme::fg(theme.dim);
    let accent = theme.accent;
    let link = theme.link;
    for (ev, range) in Parser::new_ext(text, OPTIONS).into_offset_iter() {
        let after_paragraph = std::mem::take(&mut r.after_paragraph);
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => {
                    r.flush();
                    r.push_style(|s| s.add_modifier(Modifier::BOLD).fg(accent));
                }
                Tag::Strong => r.push_style(|s| s.add_modifier(Modifier::BOLD)),
                Tag::Emphasis => r.push_style(|s| s.add_modifier(Modifier::ITALIC)),
                Tag::Strikethrough => r.push_style(|s| s.add_modifier(Modifier::CROSSED_OUT)),
                Tag::Link { dest_url, .. } => {
                    r.link = Some(dest_url.to_string());
                    r.push_style(|s| s.fg(link).add_modifier(Modifier::UNDERLINED));
                }
                Tag::CodeBlock(kind) => {
                    r.flush();
                    r.in_code = true;
                    if let CodeBlockKind::Fenced(lang) = kind {
                        if !lang.is_empty() {
                            r.lines.push(Line::styled(format!("  {lang}"), dim));
                        }
                        r.code = Some(Code {
                            lang: lang.to_string(),
                            closed: fence_closed(&text[range]),
                            text: String::new(),
                        });
                    }
                }
                Tag::List(start) => {
                    // A list that starts an item ("- 6. step") goes on the item's line, not under an empty bullet.
                    if !r.bare_marker() {
                        r.flush();
                    }
                    // "Steps:" and the list under it read as one block, as the model wrote them.
                    if after_paragraph
                        && r.lists.is_empty()
                        && r.lines.last().is_some_and(|l| l.width() == 0)
                    {
                        r.lines.pop();
                    }
                    r.lists.push(start);
                }
                Tag::Item => {
                    let shared = r.bare_marker();
                    if !shared {
                        r.flush();
                    }
                    let depth = r.lists.len().saturating_sub(1);
                    let marker = match r.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}. ", *n - 1)
                        }
                        _ => "• ".to_string(),
                    };
                    let marker = if shared {
                        marker
                    } else {
                        format!("{}{marker}", "  ".repeat(depth))
                    };
                    r.text(&marker, dim);
                    r.marker = Some(marker);
                }
                Tag::BlockQuote(_) => {
                    r.flush();
                    r.quote += 1;
                }
                Tag::HtmlBlock => r.flush(),
                Tag::Table(align) => {
                    r.flush();
                    r.table = Some(Table {
                        align,
                        rows: Vec::new(),
                        row: Vec::new(),
                    });
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    r.styles.pop();
                    r.gap();
                }
                TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough => {
                    r.styles.pop();
                }
                TagEnd::Link => {
                    r.styles.pop();
                    if let Some(url) = r.link.take() {
                        let shown: String = r.spans.iter().map(|s| s.content.as_ref()).collect();
                        if !url.is_empty() && !shown.ends_with(url.as_str()) {
                            r.text(&format!(" ({url})"), dim);
                        }
                    }
                }
                TagEnd::Paragraph => {
                    r.gap();
                    r.after_paragraph = true;
                }
                TagEnd::CodeBlock => {
                    r.in_code = false;
                    if let Some(c) = r.code.take() {
                        r.code_lines(c, code, &theme.code_theme);
                    }
                    r.gap();
                }
                TagEnd::Item => r.flush(),
                TagEnd::List(_) => {
                    r.lists.pop();
                    r.gap();
                }
                // An HTML block is a block of its own: what follows starts on a new line after a gap, not on its
                // last line.
                TagEnd::HtmlBlock => r.gap(),
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut r.spans);
                    if let Some(t) = &mut r.table {
                        t.row.push(cell);
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    if let Some(t) = &mut r.table {
                        let row = std::mem::take(&mut t.row);
                        t.rows.push(row);
                    }
                }
                TagEnd::Table => {
                    if let Some(t) = r.table.take() {
                        r.lines.extend(t.lines());
                    }
                    r.gap();
                }
                TagEnd::BlockQuote(_) => {
                    r.flush();
                    r.quote = r.quote.saturating_sub(1);
                    r.gap();
                }
                _ => {}
            },
            Event::Text(t) if r.in_code => {
                if let Some(c) = &mut r.code {
                    c.text.push_str(&t);
                    continue;
                }
                for l in t.lines() {
                    r.text(&format!("  {l}"), code);
                    r.flush();
                }
            }
            Event::Text(t) => {
                let s = r.style();
                r.text(&t, s);
            }
            Event::Code(t) => r.text(&t, code),
            // HTML comes a line at a time, each ending in its line break, which ends the drawn line too.
            Event::Html(t) | Event::InlineHtml(t) => {
                for l in t.split_inclusive('\n') {
                    let s = r.style();
                    r.text(l.trim_end_matches(['\n', '\r']), s);
                    if l.ends_with('\n') {
                        r.flush();
                    }
                }
            }
            Event::SoftBreak | Event::HardBreak => r.flush(),
            Event::Rule => {
                r.flush();
                r.lines.push(Line::styled("────────", dim));
                r.gap();
            }
            Event::TaskListMarker(done) => r.text(if done { "[x] " } else { "[ ] " }, dim),
            _ => {}
        }
    }
    r.flush();
    while r.lines.last().is_some_and(|l| l.width() == 0) {
        r.lines.pop();
    }
    r.lines
}

/// Whether the source of a fenced code block ends with its closing fence: a line of at least as many of the
/// opening fence's characters. Without one the block is still arriving, or the answer ended inside it.
fn fence_closed(source: &str) -> bool {
    let mut lines = source
        .trim_end_matches(['\n', '\r'])
        .lines()
        .map(|l| l.trim_start_matches([' ', '>', '\t']).trim_end());
    let Some(open) = lines.next() else {
        return false;
    };
    let Some(c) = open.chars().next().filter(|c| *c == '`' || *c == '~') else {
        return false;
    };
    let n = open.chars().take_while(|&x| x == c).count();
    lines
        .next_back()
        .is_some_and(|l| l.len() >= n && l.chars().all(|x| x == c))
}

/// Drops the last line of an open fenced code block when it is the start of the closing fence (a backtick or two
/// of three). A streamed answer gets its closing fence one piece at a time, and until the last piece the partial
/// fence shows as a line of code that then vanishes, making the block jump.
fn trim_partial_fence(text: &str) -> &str {
    let mut open: Option<(char, usize)> = None;
    let mut last_start = 0;
    for (start, line) in line_starts(text) {
        last_start = start;
        let t = line.trim_start_matches([' ', '>', '\t']);
        let c = t.chars().next().unwrap_or(' ');
        let run = t.chars().take_while(|&x| x == c).count();
        match open {
            None if (c == '`' || c == '~') && run >= 3 => open = Some((c, run)),
            Some((m, n)) if c == m && run >= n && t.trim_end().chars().all(|x| x == m) => {
                open = None
            }
            _ => {}
        }
    }
    let Some((m, n)) = open else {
        return text;
    };
    let last = &text[last_start..];
    let t = last.trim_start_matches([' ', '>', '\t']);
    if !t.is_empty() && t.len() < n && t.chars().all(|x| x == m) {
        text[..last_start]
            .strip_suffix('\n')
            .unwrap_or(&text[..last_start])
    } else {
        text
    }
}

fn line_starts(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    text.split('\n').map(move |l| {
        let s = start;
        start += l.len() + 1;
        (s, l)
    })
}

/// Lines of the top-level blocks of one answer, by their source. While an answer streams only its end changes:
/// the blocks before its last two are settled, kept drawn and not parsed again, and of the last two only a block
/// whose source changed is drawn again.
#[derive(Default)]
pub struct Blocks {
    drawn: HashMap<String, Vec<Line<'static>>>,
    settled: Settled,
}

/// The start of an answer that text added at its end can no longer change, with its lines.
#[derive(Default)]
struct Settled {
    source: String,
    lines: Vec<Line<'static>>,
    last_kind: Option<Kind>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Paragraph,
    List,
    Other,
}

/// Top-level blocks of `text`: each one's range, from the start of its first line, and kind.
fn top_blocks(
    parser: &mut pulldown_cmark::OffsetIter<'_, pulldown_cmark::DefaultBrokenLinkCallback>,
    text: &str,
) -> Vec<(std::ops::Range<usize>, Kind)> {
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut open: Option<(usize, Kind)> = None;
    for (ev, range) in parser {
        match ev {
            Event::Start(tag) => {
                if depth == 0 {
                    let kind = match tag {
                        Tag::Paragraph => Kind::Paragraph,
                        Tag::List(_) => Kind::List,
                        _ => Kind::Other,
                    };
                    open = Some((range.start, kind));
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if let Some((start, kind)) = open.take() {
                        blocks.push((start..range.end, kind));
                    }
                }
            }
            _ if depth == 0 => blocks.push((range, Kind::Other)),
            _ => {}
        }
    }
    // From the start of the line, so an indented code block keeps the indent that makes it one.
    for (range, _) in &mut blocks {
        range.start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
    }
    blocks
}

/// [`render`], reusing what `cache` drew of the same answer before. The result is the same as `render`'s.
pub fn render_cached(text: &str, cache: &mut Blocks) -> Vec<Line<'static>> {
    let cleaned = plan_heading(&clean(text));
    let text = trim_partial_fence(&cleaned);
    let settled = std::mem::take(&mut cache.settled);
    let (base, mut out, mut last_kind) =
        if !settled.source.is_empty() && text.starts_with(settled.source.as_str()) {
            (settled.source.len(), settled.lines, settled.last_kind)
        } else {
            (0, Vec::new(), None)
        };
    let tail = &text[base..];
    let mut parser = Parser::new_ext(tail, OPTIONS).into_offset_iter();
    // A reference link resolves through a definition anywhere in the text, so the same block can draw differently
    // depending on the rest; such answers are rare and are drawn whole.
    if parser.reference_definitions().iter().next().is_some() {
        cache.drawn.clear();
        return render(text);
    }
    let blocks = top_blocks(&mut parser, tail);
    let (kept_lines, kept_kind) = (out.len(), last_kind);
    let mut previous = std::mem::take(&mut cache.drawn);
    // Where each block began: its offset in `text`, the lines before it and the kind of the block before it.
    let mut starts: Vec<(usize, usize, Option<Kind>)> = Vec::new();
    for (range, kind) in &blocks {
        let source = &tail[range.clone()];
        let lines = match cache.drawn.get(source) {
            Some(l) => l.clone(),
            None => {
                let l = previous.remove(source).unwrap_or_else(|| render(source));
                let shown = l.clone();
                cache.drawn.insert(source.to_string(), l);
                shown
            }
        };
        if lines.is_empty() {
            continue;
        }
        starts.push((base + range.start, out.len(), last_kind));
        // Blocks are set apart by an empty line, except a list straight under a paragraph, as render does.
        if last_kind.is_some() && !(last_kind == Some(Kind::Paragraph) && *kind == Kind::List) {
            out.push(Line::default());
        }
        out.extend(lines);
        last_kind = Some(*kind);
    }
    // Text added later can change the last block (a paragraph turning into a heading, a list growing) and, through
    // the blank lines between them, the one before; everything before those two stays as it is.
    let two_back = starts
        .len()
        .checked_sub(2)
        .and_then(|i| starts.get(i))
        .copied();
    // Lines that cannot be kept settle nothing: the next call draws from the start.
    cache.settled = match two_back {
        Some((at, n, kind)) if at > base => out.get(..n).map(|lines| Settled {
            source: text[..at].to_string(),
            lines: lines.to_vec(),
            last_kind: kind,
        }),
        _ => out.get(..kept_lines).map(|lines| Settled {
            source: text[..base].to_string(),
            lines: lines.to_vec(),
            last_kind: kept_kind,
        }),
    }
    .unwrap_or_default();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_is_drawn_under_a_heading_without_its_tags() {
        let text = "Here it is.\n<proposed_plan>\n1. Write a.txt\n2. Test it\n</proposed_plan>\n";
        let drawn: Vec<String> = render(text).iter().map(|l| l.to_string()).collect();
        assert!(
            !drawn.iter().any(|l| l.contains("proposed_plan")),
            "{drawn:?}"
        );
        assert!(drawn.iter().any(|l| l.trim() == "Plan"), "{drawn:?}");
        assert!(
            drawn.iter().any(|l| l.contains("1. Write a.txt")),
            "{drawn:?}"
        );
        assert!(drawn.iter().any(|l| l.contains("2. Test it")), "{drawn:?}");
    }

    fn texts(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn tabs_and_escapes_do_not_reach_the_terminal() {
        assert_eq!(clean("     1\t# title"), "     1  # title");
        assert_eq!(clean("a\tb\n\tc"), "a   b\n    c");
        assert_eq!(clean("\u{1b}[31mred\u{1b}[0m ok\r"), "red ok");
        assert_eq!(clean("\u{1b}]0;title\u{7}x"), "x");
        assert_eq!(clean("\u{1b}]8;;http://x\u{1b}\\link"), "link");
    }

    #[test]
    fn a_list_that_starts_an_item_shares_the_items_line() {
        let lines = render("Kalanlar:\n- 6. `sandbox` kipi\n- 5. Biçimlendirici\n- README\n\nson");
        assert_eq!(
            texts(&lines),
            [
                "Kalanlar:",
                "• 6. sandbox kipi",
                "• 5. Biçimlendirici",
                "• README",
                "",
                "son"
            ]
        );
        // A list under an item's own text goes on a line of its own, indented.
        assert_eq!(
            texts(&render("- one\n  - two\n  - three")),
            ["• one", "  • two", "  • three"]
        );
    }

    #[test]
    fn markdown_is_drawn_without_its_markers() {
        let lines = render("**Ne yapıyor:**\n- bir `kod`\n- iki\n\n## Başlık\n\nson");
        assert_eq!(
            texts(&lines),
            ["Ne yapıyor:", "• bir kod", "• iki", "", "Başlık", "", "son"]
        );
        let bold = &lines[0].spans[0];
        assert!(bold.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn code_blocks_keep_their_lines() {
        let lines = render("Run:\n\n```bash\ncargo test\n\techo hi\n```\n\n1. one\n2. two");
        assert_eq!(
            texts(&lines),
            [
                "Run:",
                "",
                "  bash",
                "  cargo test",
                "      echo hi",
                "",
                "1. one",
                "2. two"
            ]
        );
    }

    /// The foreground colours of the spans of `lines` after their indent.
    fn colours(lines: &[Line<'_>]) -> std::collections::HashSet<Option<ratatui::style::Color>> {
        lines
            .iter()
            .flat_map(|l| &l.spans)
            .filter(|s| !s.content.trim().is_empty())
            .map(|s| s.style.fg)
            .collect()
    }

    #[test]
    fn a_closed_code_block_is_coloured_by_its_language_with_its_text_unchanged() {
        let source = "```rust\nfn main() {\n    let x = \"hi\"; // note\n\n}\n```";
        let lines = render(source);
        assert_eq!(
            texts(&lines),
            [
                "  rust",
                "  fn main() {",
                "      let x = \"hi\"; // note",
                "  ",
                "  }"
            ]
        );
        assert!(colours(&lines[1..]).len() > 1, "{lines:?}");
        // Inside a quote and a list the text is what a block that is not coloured has.
        let quoted = render("> ```py\n> x = 1\n> ```\n\n- item\n\n  ```sh\n  ls -l\n  ```");
        assert_eq!(
            texts(&quoted),
            ["  py", "│   x = 1", "", "• item", "  sh", "  ls -l"]
        );
    }

    #[test]
    fn code_in_an_unknown_language_or_still_arriving_keeps_the_plain_code_colour() {
        let plain = Some(crate::theme::current().code);
        let unknown = render("```nosuchlanguage\nfn main() {}\nlet x = 1;\n```");
        assert_eq!(colours(&unknown[1..]), [plain].into());
        let open = render("```rust\nfn main() {}\nlet x = 1;");
        assert_eq!(texts(&open), ["  rust", "  fn main() {}", "  let x = 1;"]);
        assert_eq!(colours(&open[1..]), [plain].into());
        let bare = render("```\nfn main() {}\n```");
        assert_eq!(colours(&bare), [plain].into());
    }

    #[test]
    fn only_a_fence_as_long_as_the_opening_one_closes_a_block() {
        assert!(fence_closed("```rust\nx\n```\n"));
        assert!(fence_closed("> ~~~~\n> x\n> ~~~~~"));
        assert!(!fence_closed("````\nx\n```"));
        assert!(!fence_closed("```rust\nx"));
        assert!(!fence_closed("```"));
    }

    #[test]
    fn a_partial_closing_fence_is_not_shown() {
        assert_eq!(
            trim_partial_fence("```rust\nfn a() {}\n``"),
            "```rust\nfn a() {}"
        );
        assert_eq!(trim_partial_fence("> ~~~~\n> x\n> ~~~"), "> ~~~~\n> x");
        // Closed, empty last line, or a backtick in code that is not a fence: kept.
        assert_eq!(trim_partial_fence("```\nx\n```"), "```\nx\n```");
        assert_eq!(trim_partial_fence("```\nx\n"), "```\nx\n");
        assert_eq!(trim_partial_fence("```\nx\n`a`"), "```\nx\n`a`");
        assert_eq!(trim_partial_fence("no code\n``"), "no code\n``");
    }

    #[test]
    fn blocks_draw_as_the_whole_does_and_are_reused() {
        let samples = [
            "**Ne yapıyor:**\n- bir `kod`\n- iki\n\n## Başlık\n\nson",
            "Run:\n\n```bash\ncargo test\n\techo hi\n```\n\n1. one\n2. two",
            "a\n\n    indented code\n\n> quote\n> more\n\n---\n\n- [x] done\n- [ ] todo\n\nend [l](https://x.dev)",
            "para\n\n\n\n\nafter many blanks\n- list\n  - nested\n\ntext",
            "[ref][1] link\n\n[1]: https://x.dev",
            "```\nopen code\n``",
            "<div>\nhi\n</div>\n\nafter\n\n<!-- note -->\n- item",
            "intro\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nend",
            "Code:\n\n```rust\nfn a() -> u8 { 1 }\n```\n\nafter",
        ];
        for s in samples {
            let mut cache = Blocks::default();
            assert_eq!(render_cached(s, &mut cache), render(s), "{s:?}");
            assert_eq!(render_cached(s, &mut cache), render(s), "{s:?}");
        }

        // An answer arriving a few characters at a time draws like the whole at every step.
        let answer =
            samples[..4].join("\n\n") + "\n\nSteps:\n1. a\n2. b\n\nTitle\n===\n\n```\ncode\n```\n\n```rust\nlet x = 1;\n```\n";
        let mut cache = Blocks::default();
        let chars: Vec<char> = answer.chars().collect();
        for n in (1..=chars.len()).step_by(3).chain([chars.len()]) {
            let part: String = chars[..n].iter().collect();
            assert_eq!(render_cached(&part, &mut cache), render(&part), "{part:?}");
        }

        let mut cache = Blocks::default();
        render_cached("# Title\n\nfirst paragraph", &mut cache);
        assert_eq!(cache.settled.source, "");
        render_cached("# Title\n\nfirst paragraph\n\nsecond", &mut cache);
        // The heading is settled: drawn, and not parsed again while the answer grows.
        assert_eq!(cache.settled.source, "# Title\n\n");
        assert_eq!(cache.settled.lines.len(), 1);
        assert_eq!(cache.drawn.len(), 3);
        render_cached("# Title\n\nfirst paragraph\n\nsecond\n\nthird", &mut cache);
        // Only the blocks after the settled heading were parsed this time.
        assert_eq!(cache.drawn.len(), 3);
        assert!(!cache.drawn.keys().any(|k| k.starts_with("# Title")));
        // A different answer in the same cache starts over.
        assert_eq!(render_cached("other", &mut cache), render("other"));
    }

    #[test]
    fn text_after_an_html_block_starts_its_own_line() {
        assert_eq!(
            texts(&render("<div>\nhi\n</div>\n\nafter")),
            ["<div>", "hi", "</div>", "", "after"]
        );
        assert_eq!(
            texts(&render("intro\n\n<details>\n\n**bold**")),
            ["intro", "", "<details>", "", "bold"]
        );
    }

    #[test]
    fn tables_are_drawn_with_borders() {
        let lines =
            render("| Modül | Görev |\n|---|--:|\n| `core` | oturum |\n| tui | ekran |\n\nsonra");
        assert_eq!(
            texts(&lines),
            [
                "┌───────┬────────┐",
                "│ Modül │  Görev │",
                "├───────┼────────┤",
                "│ core  │ oturum │",
                "├───────┼────────┤",
                "│ tui   │  ekran │",
                "└───────┴────────┘",
                "",
                "sonra",
            ]
        );
        assert!(lines[1].spans[1..]
            .iter()
            .any(|s| s.style.add_modifier.contains(Modifier::BOLD)));
    }

    #[test]
    fn links_show_their_target() {
        assert_eq!(
            texts(&render("[docs](https://x.dev) and <https://y.dev>")),
            ["docs (https://x.dev) and https://y.dev"]
        );
    }
}
