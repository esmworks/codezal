//! Which entries the transcript draws together. Calls that only look around, one after another, read as one line;
//! the entries themselves stay as they came, so a session read back is drawn the same way.

use std::collections::HashSet;
use std::ops::Range;

use codezal_protocol::{ToolCallStatus, ToolKind};

use crate::app::Entry;

/// One item of the transcript, drawn in rows of its own.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// One entry as it is.
    One(usize),
    /// Calls that only looked around, one after another, with the thoughts between them: one line until opened.
    Explored { range: Range<usize>, open: bool },
}

impl Item {
    /// The entries it draws.
    pub fn range(&self) -> Range<usize> {
        match self {
            Item::One(i) => *i..*i + 1,
            Item::Explored { range, .. } => range.clone(),
        }
    }
}

/// The items `entries` are drawn as. With `flat`, as Ctrl+O asks, each entry is its own; otherwise calls that
/// looked around are put together, and those whose key is in `open` show each call.
pub fn items(entries: &[Entry], open: &HashSet<String>, flat: bool) -> Vec<Item> {
    let mut out = Vec::with_capacity(entries.len());
    let mut i = 0;
    while i < entries.len() {
        let end = if flat { i } else { exploring_run(entries, i) };
        if end > i {
            let range = i..end;
            let open = key(entries, &range).is_some_and(|k| open.contains(&k));
            out.push(Item::Explored { range, open });
            i = end;
        } else {
            out.push(Item::One(i));
            i += 1;
        }
    }
    out
}

/// The key a group is opened by: its first call's id, which stays as the group grows.
pub fn key(entries: &[Entry], range: &Range<usize>) -> Option<String> {
    entries[range.clone()].iter().find_map(|e| match e {
        Entry::Tool { id, .. } => Some(format!("explored:{id}")),
        _ => None,
    })
}

/// A call that only looked around and did not fail: a failure stays on its own line, where its message shows.
pub fn exploring(e: &Entry) -> bool {
    matches!(
        e,
        Entry::Tool {
            kind: Some(ToolKind::Read | ToolKind::Search | ToolKind::Fetch),
            status,
            subagent: false,
            ..
        } if *status != ToolCallStatus::Failed
    )
}

/// Where a run of two or more looking calls starting at `i` ends, the thoughts between them included; `i` when
/// there is none. A thought after the last call is left out, so one being written shows as it comes.
fn exploring_run(entries: &[Entry], i: usize) -> usize {
    if !exploring(&entries[i]) {
        return i;
    }
    let (mut calls, mut end) = (0, i);
    for (j, e) in entries.iter().enumerate().skip(i) {
        if exploring(e) {
            calls += 1;
            end = j + 1;
        } else if !matches!(e, Entry::Thought(_)) {
            break;
        }
    }
    if calls >= 2 {
        end
    } else {
        i
    }
}

/// What looking calls did, counted: "3 files, 2 searches".
pub fn exploring_counts(entries: &[Entry]) -> String {
    let (mut files, mut searches, mut lists, mut fetches) = (0, 0, 0, 0);
    for e in entries {
        if let Entry::Tool {
            kind: Some(kind),
            title,
            ..
        } = e
        {
            match kind {
                ToolKind::Read => files += 1,
                ToolKind::Search if title.starts_with("List") => lists += 1,
                ToolKind::Search => searches += 1,
                ToolKind::Fetch => fetches += 1,
                _ => {}
            }
        }
    }
    [
        (files, "file", "files"),
        (searches, "search", "searches"),
        (lists, "list", "lists"),
        (fetches, "fetch", "fetches"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
    .collect::<Vec<_>>()
    .join(", ")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn call(id: &str, kind: ToolKind, title: &str, status: ToolCallStatus) -> Entry {
        Entry::Tool {
            id: id.into(),
            title: title.into(),
            kind: Some(kind),
            detail: String::new(),
            status,
            output: "out".into(),
            took: Some(std::time::Duration::from_millis(500)),
            children: Vec::new(),
            subagent: false,
            sub_session: None,
            started: None,
        }
    }

    pub fn read(id: &str) -> Entry {
        call(
            id,
            ToolKind::Read,
            &format!("Read {id}.rs"),
            ToolCallStatus::Completed,
        )
    }

    #[test]
    fn looking_calls_in_a_row_are_one_item_with_the_thoughts_between_them() {
        let entries = vec![
            Entry::User("look".into()),
            read("a"),
            Entry::Thought("hm".into()),
            call("b", ToolKind::Search, "Grep x", ToolCallStatus::Completed),
            Entry::Thought("now this".into()),
            call("c", ToolKind::Execute, "ls", ToolCallStatus::Completed),
            read("d"),
            Entry::Agent("done".into()),
        ];
        let none = HashSet::new();
        assert_eq!(
            items(&entries, &none, false),
            [
                Item::One(0),
                Item::Explored {
                    range: 1..4,
                    open: false
                },
                Item::One(4),
                Item::One(5),
                Item::One(6),
                Item::One(7),
            ]
        );
        assert_eq!(exploring_counts(&entries[1..4]), "1 file, 1 search");
        // Opened by its first call's id; Ctrl+O shows every entry on its own.
        let open = HashSet::from(["explored:a".to_string()]);
        assert!(matches!(
            items(&entries, &open, false)[1],
            Item::Explored { open: true, .. }
        ));
        assert_eq!(items(&entries, &none, true).len(), entries.len());
    }

    #[test]
    fn a_failed_call_or_a_subagent_breaks_the_run() {
        let mut sub = read("s");
        if let Entry::Tool { subagent, .. } = &mut sub {
            *subagent = true;
        }
        let entries = vec![
            read("a"),
            call("b", ToolKind::Read, "Read b", ToolCallStatus::Failed),
            read("c"),
            sub,
            read("d"),
        ];
        assert!(items(&entries, &HashSet::new(), false)
            .iter()
            .all(|i| matches!(i, Item::One(_))));
    }

    #[test]
    fn counts_name_what_was_looked_at() {
        let entries = vec![
            read("a"),
            read("b"),
            call("l", ToolKind::Search, "List src", ToolCallStatus::Completed),
            call(
                "f",
                ToolKind::Fetch,
                "Fetch https://x",
                ToolCallStatus::Completed,
            ),
            call(
                "g",
                ToolKind::Search,
                "Find *.rs",
                ToolCallStatus::InProgress,
            ),
        ];
        assert_eq!(
            exploring_counts(&entries),
            "2 files, 1 search, 1 list, 1 fetch"
        );
    }
}
