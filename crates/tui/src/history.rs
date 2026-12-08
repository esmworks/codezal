//! The messages typed before, for ↑ and ↓ in the input. They are kept in one file for every folder, so a message
//! from another project or an earlier run can be sent again; the newest [`LIMIT`] are kept.
//!
//! Each line of the file is `{"text": ...}`. A line is added with one write to the file opened for appending, so
//! two codezal processes do not mix their lines. Once the file holds twice as many as are kept it is cut back to
//! the newest: written whole to a file of this process's own and renamed over it, so two processes cutting it at
//! once do not write into one file. A line another process adds while the file is being cut can be lost.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// How many messages are kept.
pub const LIMIT: usize = 100;

pub struct History {
    /// The file, or `None` when nothing is written (tests).
    path: Option<PathBuf>,
    /// Oldest first.
    entries: Vec<String>,
    /// The entry shown in the input while going through them, and what was typed before the first ↑.
    at: Option<usize>,
    draft: String,
}

impl History {
    /// The messages kept in `path`; none when it cannot be read.
    pub fn load(path: PathBuf) -> History {
        let entries = std::fs::read_to_string(&path)
            .map(|text| parse(&text))
            .unwrap_or_default();
        History {
            path: Some(path),
            entries,
            at: None,
            draft: String::new(),
        }
    }

    #[cfg(test)]
    pub fn in_memory(entries: &[&str]) -> History {
        History {
            path: None,
            entries: entries.iter().map(|e| e.to_string()).collect(),
            at: None,
            draft: String::new(),
        }
    }

    /// The messages kept, oldest first.
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// The newest message older than entry `below` (or than all of them) that holds `query`, case aside.
    pub fn find(&self, query: &str, below: Option<usize>) -> Option<usize> {
        let query = query.to_lowercase();
        let end = below.unwrap_or(self.entries.len());
        self.entries
            .get(..end.min(self.entries.len()))
            .unwrap_or_default()
            .iter()
            .rposition(|e| e.to_lowercase().contains(&query))
    }

    /// Whether `input` is an entry ↑ or ↓ put there and left unchanged, so the next ↑ or ↓ goes on through them.
    pub fn browsing(&self, input: &str) -> bool {
        self.at
            .is_some_and(|i| self.entries.get(i).is_some_and(|e| e.as_str() == input))
    }

    /// The message before the one shown (or the newest, when none is), keeping `input` to come back to.
    pub fn older(&mut self, input: &str) -> Option<String> {
        let to = match self.at {
            Some(i) if self.browsing(input) => i.checked_sub(1)?,
            _ => {
                self.draft = input.to_string();
                self.entries.len().checked_sub(1)?
            }
        };
        let entry = self.entries.get(to)?.clone();
        self.at = Some(to);
        Some(entry)
    }

    /// The message after the one shown, or what was typed before the first ↑ after the newest one.
    pub fn newer(&mut self, input: &str) -> Option<String> {
        if !self.browsing(input) {
            return None;
        }
        let i = self.at?;
        if let Some(next) = self.entries.get(i + 1) {
            let next = next.clone();
            self.at = Some(i + 1);
            Some(next)
        } else {
            self.at = None;
            Some(std::mem::take(&mut self.draft))
        }
    }

    /// Adds a message just sent, unless it repeats the one before it, and stops going through them.
    pub fn add(&mut self, text: &str) {
        self.at = None;
        self.draft.clear();
        let text = text.trim();
        if text.is_empty() || self.entries.last().is_some_and(|e| e == text) {
            return;
        }
        self.entries.push(text.to_string());
        if self.entries.len() > LIMIT {
            self.entries.drain(..self.entries.len() - LIMIT);
        }
        // The screen is the terminal's, so a file that cannot be written is not reported; the messages are still
        // there for this run.
        if let Some(path) = &self.path {
            let _ = append(path, text);
        }
    }
}

/// The messages in the file's text, newest last, at most [`LIMIT`]; lines that cannot be read are skipped.
fn parse(text: &str) -> Vec<String> {
    let mut entries: Vec<String> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| v.get("text").and_then(Value::as_str).map(str::to_string))
        .filter(|t| !t.trim().is_empty())
        .collect();
    if entries.len() > LIMIT {
        entries.drain(..entries.len() - LIMIT);
    }
    entries
}

fn append(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut line = json!({ "text": text }).to_string();
    line.push('\n');
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    private(&mut options);
    options.open(path)?.write_all(line.as_bytes())?;
    let all = std::fs::read_to_string(path)?;
    if all.lines().count() > 2 * LIMIT {
        let kept: String = parse(&all)
            .into_iter()
            .map(|t| json!({ "text": t }).to_string() + "\n")
            .collect();
        let tmp = path.with_extension(format!("jsonl.{}.tmp", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.create(true).write(true).truncate(true);
        private(&mut options);
        options.open(&tmp)?.write_all(kept.as_bytes())?;
        std::fs::rename(&tmp, path)?;
    }
    Ok(())
}

/// Messages may hold what is not for other users of the machine: the file is readable by its owner only.
fn private(options: &mut std::fs::OpenOptions) {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    #[cfg(not(unix))]
    let _ = options;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_finds_the_newest_message_holding_the_words_then_older_ones() {
        let h = History::in_memory(&["cargo test", "git push", "Cargo build", "ls"]);
        assert_eq!(h.find("cargo", None), Some(2));
        assert_eq!(h.find("cargo", Some(2)), Some(0));
        assert_eq!(h.find("cargo", Some(0)), None);
        assert_eq!(h.find("", None), Some(3));
        assert_eq!(h.find("nothing", None), None);
    }

    #[test]
    fn up_goes_back_through_the_messages_and_down_returns_to_the_draft() {
        let mut h = History::in_memory(&["one", "two"]);
        assert_eq!(h.older("draft").as_deref(), Some("two"));
        assert!(h.browsing("two"));
        assert_eq!(h.older("two").as_deref(), Some("one"));
        assert_eq!(h.older("one"), None, "nothing before the oldest");
        assert_eq!(h.newer("one").as_deref(), Some("two"));
        assert_eq!(h.newer("two").as_deref(), Some("draft"));
        assert!(!h.browsing("draft"));
        assert_eq!(h.newer("draft"), None);
    }

    #[test]
    fn an_edited_entry_is_no_longer_gone_through() {
        let mut h = History::in_memory(&["one", "two"]);
        h.older("");
        assert!(!h.browsing("two!"));
        assert_eq!(h.newer("two!"), None);
        // ↑ from the edited text starts again at the newest, keeping the edit as the draft.
        assert_eq!(h.older("two!").as_deref(), Some("two"));
        assert_eq!(h.newer("two").as_deref(), Some("two!"));
    }

    #[test]
    fn messages_are_kept_in_the_file_without_repeats_and_cut_to_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sub/prompt-history.jsonl");
        let mut h = History::load(path.clone());
        h.add("first");
        h.add("first");
        h.add("  ");
        h.add("second\nline");
        let again = History::load(path.clone());
        assert_eq!(again.entries, ["first", "second\nline"]);

        for n in 0..2 * LIMIT + 5 {
            h.add(&format!("m{n}"));
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.lines().count() <= 2 * LIMIT);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "still private after being cut back");
        }
        let again = History::load(path);
        assert_eq!(again.entries.len(), LIMIT);
        assert_eq!(
            again.entries.last().unwrap(),
            &format!("m{}", 2 * LIMIT + 4)
        );
    }
}
