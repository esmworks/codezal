//! A thought on one line, named by a sentence of it, or whole.

use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use super::cut_line;
use crate::markdown::{clean, plain};
use crate::theme::{current as theme, fg};

/// A thought: whole, as it was written, or on one line that does not grow as it streams, so what is under it
/// stays put. Being written, the line names its latest finished sentence; written, its first.
pub(super) fn thought_lines(
    text: &str,
    whole: bool,
    live: bool,
    head: Option<&str>,
    width: u16,
) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    if whole {
        return plain(text, dim.add_modifier(Modifier::ITALIC));
    }
    let (mark, label, head) = if live {
        (
            Span::styled("◐ ", fg(theme().warning)),
            "Thinking",
            head.map(str::to_string),
        )
    } else {
        (
            Span::styled("▸ ", fg(theme().success)),
            "Thought",
            headline(text, true),
        )
    };
    let mut spans = vec![mark, Span::styled(label, dim)];
    match head {
        Some(h) => {
            spans.push(Span::styled(": ", dim));
            spans.push(Span::styled(h, dim.add_modifier(Modifier::ITALIC)));
        }
        None if live => spans.push(Span::styled("…", dim)),
        None => {}
    }
    vec![cut_line(spans, width as usize)]
}

/// What a thought is about, in one sentence: a heading the model set in bold (`**Reading the tests**`) or else a
/// sentence of it, Markdown marks taken out. `done` asks for the first; otherwise the latest finished one, a
/// sentence counting as finished once whitespace follows its `.`, `!` or `?`, so a file name or a version number
/// is not cut. `None` when there is none.
pub(super) fn headline(text: &str, done: bool) -> Option<String> {
    let text = clean(text);
    let headings: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("**")?.strip_suffix("**"))
        .filter(|h| !h.trim().is_empty())
        .collect();
    let picked = if done {
        headings.first()
    } else {
        headings.last()
    };
    if let Some(h) = picked {
        return Some(h.trim().to_string());
    }
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let flat = flat.replace("**", "");
    let mut sentences = Vec::new();
    let mut start = 0;
    let chars: Vec<(usize, char)> = flat.char_indices().collect();
    for (k, &(at, c)) in chars.iter().enumerate() {
        if matches!(c, '.' | '!' | '?') && chars.get(k + 1).is_some_and(|(_, n)| *n == ' ') {
            sentences.push(flat[start..at + c.len_utf8()].trim());
            start = at + c.len_utf8();
        }
    }
    let rest = flat[start..].trim();
    if done {
        return sentences
            .first()
            .copied()
            .or((!rest.is_empty()).then_some(rest))
            .map(str::to_string);
    }
    // While it is written, a last sentence that ends the text may still grow (`3.` of `3.5`), so it waits.
    sentences.last().map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thought_is_named_by_a_sentence_that_is_not_cut_early() {
        let t = "I'm reading README.md first. Then view.rs at 0.5 speed!\n\nAfter that the tests";
        assert_eq!(
            headline(t, true).as_deref(),
            Some("I'm reading README.md first.")
        );
        // Being written, the latest sentence followed by more text; the unfinished tail waits.
        assert_eq!(
            headline(t, false).as_deref(),
            Some("Then view.rs at 0.5 speed!")
        );
        assert_eq!(headline("no sentence ends yet.", false), None);
        assert_eq!(
            headline("no sentence ends", true).as_deref(),
            Some("no sentence ends")
        );
        // A heading set in bold names it, the first once written and the latest while written.
        let bold = "**Reading the tests**\n\nSome words.\n\n**Fixing the bug**\n\nMore.";
        assert_eq!(headline(bold, true).as_deref(), Some("Reading the tests"));
        assert_eq!(headline(bold, false).as_deref(), Some("Fixing the bug"));
        assert_eq!(headline("", true), None);
    }
}
