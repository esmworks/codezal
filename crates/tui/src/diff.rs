//! A file's change as a reader wants it: the lines that changed, with a few unchanged ones around each place.

use similar::{ChangeTag, TextDiff};

/// Unchanged lines kept around each change.
const CONTEXT: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Same,
    Added,
    Removed,
    /// Unchanged lines left out between two changes.
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: Tag,
    /// The line's number: in the new file, or in the old one for a removed line. None for a gap.
    pub number: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub lines: Vec<DiffLine>,
    pub added: usize,
    pub removed: usize,
}

impl Change {
    /// The change from `old` (`None` for a new file) to `new`.
    pub fn new(old: Option<&str>, new: &str) -> Change {
        let old = old.unwrap_or("");
        let diff = TextDiff::from_lines(old, new);
        let mut lines = Vec::new();
        let (mut added, mut removed) = (0, 0);
        for (i, group) in diff.grouped_ops(CONTEXT).iter().enumerate() {
            if i > 0 {
                lines.push(DiffLine {
                    tag: Tag::Gap,
                    number: None,
                    text: String::new(),
                });
            }
            for op in group {
                for c in diff.iter_changes(op) {
                    let (tag, number) = match c.tag() {
                        ChangeTag::Equal => (Tag::Same, c.new_index()),
                        ChangeTag::Insert => {
                            added += 1;
                            (Tag::Added, c.new_index())
                        }
                        ChangeTag::Delete => {
                            removed += 1;
                            (Tag::Removed, c.old_index())
                        }
                    };
                    let text = c.value().trim_end_matches(['\n', '\r']).to_string();
                    lines.push(DiffLine {
                        tag,
                        number: number.map(|n| n + 1),
                        text,
                    });
                }
            }
        }
        Change {
            lines,
            added,
            removed,
        }
    }

    /// `+3 -1`, or nothing when no line changed.
    pub fn counts(&self) -> String {
        match (self.added, self.removed) {
            (0, 0) => String::new(),
            (a, 0) => format!("+{a}"),
            (0, r) => format!("-{r}"),
            (a, r) => format!("+{a} -{r}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(c: &Change) -> Vec<String> {
        c.lines
            .iter()
            .map(|l| {
                let mark = match l.tag {
                    Tag::Same => ' ',
                    Tag::Added => '+',
                    Tag::Removed => '-',
                    Tag::Gap => '⋮',
                };
                match l.number {
                    Some(n) => format!("{n}{mark}{}", l.text),
                    None => mark.to_string(),
                }
            })
            .collect()
    }

    #[test]
    fn a_change_shows_its_lines_with_a_little_around_them() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n";
        let new = "a\nB\nc\nd\ne\nf\ng\nh\ni\nJ\n";
        let c = Change::new(Some(old), new);
        assert_eq!(
            shape(&c),
            ["1 a", "2-b", "2+B", "3 c", "4 d", "⋮", "8 h", "9 i", "10-j", "10+J"]
        );
        assert_eq!(c.counts(), "+2 -2");
    }

    #[test]
    fn a_new_file_is_all_added() {
        let c = Change::new(None, "one\ntwo");
        assert_eq!(shape(&c), ["1+one", "2+two"]);
        assert_eq!(c.counts(), "+2");
        assert_eq!(Change::new(Some("x\n"), "x\n").counts(), "");
    }
}
