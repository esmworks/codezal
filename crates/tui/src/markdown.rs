//! Turns text into lines a terminal can draw: control characters removed and, for the agent's answers, Markdown
//! drawn with styles instead of shown as raw `**` and backticks.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

const TAB_STOP: usize = 4;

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
    link: Option<String>,
    /// The last block was a paragraph, so a list that follows belongs under it.
    after_paragraph: bool,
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

    fn flush(&mut self) {
        if self.spans.is_empty() {
            return;
        }
        let mut spans = Vec::new();
        if self.quote > 0 {
            spans.push(Span::styled(
                "│ ".repeat(self.quote),
                Style::default().fg(Color::DarkGray),
            ));
        }
        spans.append(&mut self.spans);
        self.lines.push(Line::from(spans));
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
    let text = clean(text);
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut r = Renderer {
        lines: Vec::new(),
        spans: Vec::new(),
        styles: Vec::new(),
        lists: Vec::new(),
        quote: 0,
        in_code: false,
        link: None,
        after_paragraph: false,
    };
    let code = Style::default().fg(Color::Yellow);
    let dim = Style::default().fg(Color::DarkGray);
    for ev in Parser::new_ext(&text, opts) {
        let after_paragraph = std::mem::take(&mut r.after_paragraph);
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => {
                    r.flush();
                    r.push_style(|s| s.add_modifier(Modifier::BOLD).fg(Color::Cyan));
                }
                Tag::Strong => r.push_style(|s| s.add_modifier(Modifier::BOLD)),
                Tag::Emphasis => r.push_style(|s| s.add_modifier(Modifier::ITALIC)),
                Tag::Strikethrough => r.push_style(|s| s.add_modifier(Modifier::CROSSED_OUT)),
                Tag::Link { dest_url, .. } => {
                    r.link = Some(dest_url.to_string());
                    r.push_style(|s| s.fg(Color::Blue).add_modifier(Modifier::UNDERLINED));
                }
                Tag::CodeBlock(kind) => {
                    r.flush();
                    r.in_code = true;
                    if let CodeBlockKind::Fenced(lang) = kind {
                        if !lang.is_empty() {
                            r.lines.push(Line::styled(format!("  {lang}"), dim));
                        }
                    }
                }
                Tag::List(start) => {
                    r.flush();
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
                    r.flush();
                    let depth = r.lists.len().saturating_sub(1);
                    let marker = match r.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}. ", *n - 1)
                        }
                        _ => "• ".to_string(),
                    };
                    r.text(&format!("{}{marker}", "  ".repeat(depth)), dim);
                }
                Tag::BlockQuote(_) => {
                    r.flush();
                    r.quote += 1;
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
                    r.gap();
                }
                TagEnd::Item => r.flush(),
                TagEnd::List(_) => {
                    r.lists.pop();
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
            Event::Html(t) | Event::InlineHtml(t) => {
                for (i, l) in t.lines().enumerate() {
                    if i > 0 {
                        r.flush();
                    }
                    let s = r.style();
                    r.text(l, s);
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn links_show_their_target() {
        assert_eq!(
            texts(&render("[docs](https://x.dev) and <https://y.dev>")),
            ["docs (https://x.dev) and https://y.dev"]
        );
    }
}
