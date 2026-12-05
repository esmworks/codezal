//! A conversation as a Markdown file, for `/export`: messages, answers and the calls made, with each edit's change
//! and each command's output.

use std::path::{Path, PathBuf};

use codezal_protocol::{ToolCallStatus, ToolKind};

use crate::app::Entry;
use crate::diff::Tag;

/// The transcript as Markdown under `title`.
pub fn markdown(entries: &[Entry], title: &str) -> String {
    let mut out = format!("# {}\n", one_line(title));
    for e in entries {
        match e {
            Entry::User(t) => out.push_str(&format!("\n## You\n\n{}\n", t.trim_end())),
            Entry::News(t) => out.push_str(&format!("\n## Woken\n\n{}\n", t.trim_end())),
            Entry::Agent(t) if !t.trim().is_empty() => {
                out.push_str(&format!("\n## Codezal\n\n{}\n", t.trim_end()))
            }
            Entry::Tool {
                title,
                kind,
                status,
                output,
                diff,
                ..
            } => {
                let mark = match status {
                    ToolCallStatus::Failed => " (failed)",
                    ToolCallStatus::Pending | ToolCallStatus::InProgress => " (not finished)",
                    ToolCallStatus::Completed => "",
                };
                let head = match kind {
                    Some(ToolKind::Execute) => format!("`$ {}`", one_line(title)),
                    _ => format!("**{}**", one_line(title)),
                };
                out.push_str(&format!("\n- {head}{mark}\n"));
                if let Some(change) = diff.as_ref().filter(|_| *status != ToolCallStatus::Failed) {
                    let lines: Vec<String> = change
                        .lines
                        .iter()
                        .map(|l| match l.tag {
                            Tag::Added => format!("+{}", l.text),
                            Tag::Removed => format!("-{}", l.text),
                            Tag::Same => format!(" {}", l.text),
                            Tag::Gap => "@@".to_string(),
                        })
                        .collect();
                    out.push_str(&fenced("diff", &lines.join("\n")));
                } else if !output.trim().is_empty()
                    && (*status == ToolCallStatus::Failed
                        || matches!(kind, Some(ToolKind::Execute)))
                {
                    out.push_str(&fenced("text", output.trim_end()));
                }
            }
            Entry::Plan(entries) => {
                out.push('\n');
                for p in entries {
                    let mark = if p.status == "completed" { "x" } else { " " };
                    out.push_str(&format!("- [{mark}] {}\n", one_line(&p.content)));
                }
            }
            Entry::Error(t) => out.push_str(&format!("\n> {}\n", one_line(t))),
            _ => {}
        }
    }
    out
}

/// A code block indented under a list item, fenced with more backticks than the text holds in a row.
fn fenced(lang: &str, text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or(0)
        .max(2);
    let fence = "`".repeat(longest + 1);
    let body: String = text.lines().map(|l| format!("  {l}\n")).collect();
    format!("\n  {fence}{lang}\n{body}  {fence}\n")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where `/export` writes when it is not told: `codezal-<title>.md` in `dir`, numbered when that file is there,
/// so an export never writes over a file.
pub fn default_path(dir: &Path, title: &str) -> PathBuf {
    let slug: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|w| !w.is_empty())
        .take(8)
        .collect::<Vec<_>>()
        .join("-");
    let stem = if slug.is_empty() {
        "codezal-session".to_string()
    } else {
        format!("codezal-{slug}")
    };
    let mut path = dir.join(format!("{stem}.md"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{n}.md"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(kind: ToolKind, title: &str, output: &str, diff: Option<crate::diff::Change>) -> Entry {
        Entry::Tool {
            id: "t".into(),
            title: title.into(),
            kind: Some(kind),
            detail: String::new(),
            status: ToolCallStatus::Completed,
            output: output.into(),
            took: None,
            children: Vec::new(),
            subagent: false,
            sub_session: None,
            started: None,
            looks: false,
            about: String::new(),
            diff,
        }
    }

    #[test]
    fn a_conversation_reads_as_markdown() {
        let entries = vec![
            Entry::Banner(None),
            Entry::User("fix the\ntypo".into()),
            Entry::Thought("hmm".into()),
            tool(ToolKind::Read, "Read a.rs", "secret file text", None),
            tool(ToolKind::Execute, "cargo test", "ok ```", None),
            tool(
                ToolKind::Edit,
                "Edit a.rs",
                "Edited a.rs.",
                Some(crate::diff::Change::new(Some("a\nb\n"), "a\nB\n")),
            ),
            Entry::Agent("Fixed.".into()),
        ];
        let md = markdown(&entries, "Fix  the typo");
        assert_eq!(
            md,
            "# Fix the typo\n\
             \n## You\n\nfix the\ntypo\n\
             \n- **Read a.rs**\n\
             \n- `$ cargo test`\n\n  ````text\n  ok ```\n  ````\n\
             \n- **Edit a.rs**\n\n  ```diff\n   a\n  -b\n  +B\n  ```\n\
             \n## Codezal\n\nFixed.\n"
        );
    }

    #[test]
    fn an_export_never_writes_over_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let first = default_path(dir.path(), "Fix: the parser!");
        assert_eq!(first, dir.path().join("codezal-fix-the-parser.md"));
        std::fs::write(&first, "").unwrap();
        assert_eq!(
            default_path(dir.path(), "Fix: the parser!"),
            dir.path().join("codezal-fix-the-parser-2.md")
        );
        assert_eq!(
            default_path(dir.path(), "…"),
            dir.path().join("codezal-session.md")
        );
    }
}
