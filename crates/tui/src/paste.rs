//! Long pasted text in the input, shown as a short label such as `[Pasted text #1 +7 lines]`. The input stays
//! small enough to read and change around the paste, and the text the label stands for is what is sent.

/// A paste of this many line breaks or more is shown as a label.
const LINES: usize = 2;
/// A paste longer than this is shown as a label, also on one line.
const CHARS: usize = 800;

#[derive(Default)]
pub struct Pastes {
    /// Each label in the input and the text it stands for.
    items: Vec<(String, String)>,
    /// The number of the last label; they count from 1 in each message.
    count: usize,
}

impl Pastes {
    /// The label to put in the input in place of `text`, or `None` when the text is short enough to go in whole.
    pub fn add(&mut self, text: &str) -> Option<String> {
        let lines = text.matches('\n').count();
        if lines < LINES && text.chars().count() <= CHARS {
            return None;
        }
        self.count += 1;
        let label = if lines == 0 {
            format!("[Pasted text #{}]", self.count)
        } else {
            format!("[Pasted text #{} +{lines} lines]", self.count)
        };
        self.items.push((label.clone(), text.to_string()));
        Some(label)
    }

    /// The label of `text` when it was pasted before and its label is still in `input`: pasting it again shows
    /// the text itself, to be changed. The label is forgotten.
    pub fn take_same(&mut self, input: &str, text: &str) -> Option<(String, String)> {
        let i = self
            .items
            .iter()
            .position(|(label, t)| t == text && input.contains(label.as_str()))?;
        Some(self.items.remove(i))
    }

    /// Whether `input` shows a label, to say that pasting again shows the text.
    pub fn shown_in(&self, input: &str) -> bool {
        self.items
            .iter()
            .any(|(label, _)| input.contains(label.as_str()))
    }

    /// The label that `before` (the input up to the cursor) ends with: Backspace takes it whole.
    pub fn ending(&self, before: &str) -> Option<&str> {
        self.items
            .iter()
            .map(|(label, _)| label.as_str())
            .find(|label| before.ends_with(label))
    }

    /// The label that `after` (the input from the cursor on) starts with: Delete takes it whole.
    pub fn starting(&self, after: &str) -> Option<&str> {
        self.items
            .iter()
            .map(|(label, _)| label.as_str())
            .find(|label| after.starts_with(label))
    }

    /// `input` with each label replaced by its text. A label that was changed is not one any more and stays as
    /// typed; text in a paste that reads like a label is left alone.
    pub fn expand(&self, input: &str) -> String {
        let mut found: Vec<(usize, &str, &str)> = self
            .items
            .iter()
            .filter_map(|(label, text)| {
                Some((input.find(label.as_str())?, label.as_str(), text.as_str()))
            })
            .collect();
        found.sort_by_key(|(at, ..)| *at);
        let (mut out, mut from) = (String::new(), 0);
        for (at, label, text) in found {
            if at < from {
                continue;
            }
            out.push_str(&input[from..at]);
            out.push_str(text);
            from = at + label.len();
        }
        out.push_str(&input[from..]);
        out
    }

    /// The input was sent, cleared or replaced: its labels are gone, and the next message counts from 1.
    pub fn clear(&mut self) {
        self.items.clear();
        self.count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_goes_in_whole_and_long_text_as_a_numbered_label() {
        let mut p = Pastes::default();
        assert_eq!(p.add("one line"), None);
        assert_eq!(p.add("two\nlines"), None);
        assert_eq!(
            p.add("a\nb\nc").as_deref(),
            Some("[Pasted text #1 +2 lines]")
        );
        assert_eq!(p.add(&"x".repeat(801)).as_deref(), Some("[Pasted text #2]"));
        p.clear();
        assert_eq!(
            p.add("a\nb\nc").as_deref(),
            Some("[Pasted text #1 +2 lines]")
        );
    }

    #[test]
    fn labels_are_sent_as_their_text_unless_changed() {
        let mut p = Pastes::default();
        let a = p.add("a\nb\nc").unwrap();
        let b = p.add("d\ne\nf").unwrap();
        // The second paste also holds text that reads like the first label: it is not expanded again.
        let input = format!("see {b} and {a}, not [Pasted text #9]");
        assert_eq!(
            p.expand(&input),
            "see d\ne\nf and a\nb\nc, not [Pasted text #9]"
        );
        let mut q = Pastes::default();
        let label = q.add("x\n[Pasted text #1 +2 lines]\ny").unwrap();
        assert_eq!(
            q.expand(&format!("{label}!")),
            "x\n[Pasted text #1 +2 lines]\ny!"
        );
        assert_eq!(
            p.expand("[Pasted text #1 +2 line]"),
            "[Pasted text #1 +2 line]"
        );
    }

    #[test]
    fn pasting_the_same_text_again_gives_back_its_label() {
        let mut p = Pastes::default();
        let label = p.add("a\nb\nc").unwrap();
        let input = format!("hi {label}");
        assert!(p.shown_in(&input));
        assert_eq!(p.take_same(&input, "other\n\n"), None);
        assert_eq!(p.take_same("hi", "a\nb\nc"), None, "its label was deleted");
        assert_eq!(
            p.take_same(&input, "a\nb\nc"),
            Some((label, "a\nb\nc".into()))
        );
        assert!(!p.shown_in(&input));
    }

    #[test]
    fn a_label_next_to_the_cursor_is_found_for_deleting_it_whole() {
        let mut p = Pastes::default();
        let label = p.add("a\nb\nc").unwrap();
        assert_eq!(p.ending(&format!("hi {label}")), Some(label.as_str()));
        assert_eq!(p.ending(&format!("hi {label} ")), None);
        assert_eq!(p.starting(&format!("{label} there")), Some(label.as_str()));
        assert_eq!(p.starting(&format!(" {label}")), None);
    }
}
