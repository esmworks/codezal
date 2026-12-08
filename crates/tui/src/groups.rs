//! Which entries the transcript draws together. Calls that only look around, one after another, read as one line,
//! and a finished turn's work before its answer as another; the entries themselves stay as they came, so a session
//! read back is drawn the same way.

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
    /// A finished turn's work before its answer, counted on one line. Opened, its entries follow as items of their
    /// own; closed, only those that must stay in sight do.
    Steps { range: Range<usize>, open: bool },
}

impl Item {
    /// The entries it draws, or counts.
    pub fn range(&self) -> Range<usize> {
        match self {
            Item::One(i) => *i..*i + 1,
            Item::Explored { range, .. } | Item::Steps { range, .. } => range.clone(),
        }
    }
}

/// The items `entries` are drawn as. With `flat`, as Ctrl+O asks, each entry is its own. Otherwise calls that
/// looked around are put together, and with `fold` set to whether the last turn still runs, the work of every
/// finished turn is too. A group whose key is in `open` shows what it holds, except in the turn still running,
/// where groups show it until a click closes them: there a group only grows, a row a call, so nothing on the
/// screen is taken back while the model looks around.
pub fn items(
    entries: &[Entry],
    open: &HashSet<String>,
    flat: bool,
    fold: Option<bool>,
) -> Vec<Item> {
    if flat {
        return (0..entries.len()).map(Item::One).collect();
    }
    let mut out = Vec::with_capacity(entries.len());
    let users: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.starts_turn())
        .map(|(i, _)| i)
        .collect();
    let first = users.first().copied().unwrap_or(entries.len());
    explore(entries, 0..first, open, false, &mut out);
    for (t, &u) in users.iter().enumerate() {
        let end = users.get(t + 1).copied().unwrap_or(entries.len());
        out.push(Item::One(u));
        // A turn is finished once another message follows it, or once it ended.
        let finished = fold.is_some_and(|busy| t + 1 < users.len() || !busy);
        let Some(work) = finished.then(|| work(entries, u + 1..end)).flatten() else {
            let live = fold == Some(true) && t + 1 == users.len();
            explore(entries, u + 1..end, open, live, &mut out);
            continue;
        };
        let mark = out.len();
        let item = Item::Steps {
            range: work.clone(),
            open: false,
        };
        let opened = key(entries, &item).is_some_and(|k| open.contains(&k));
        out.push(Item::Steps {
            range: work.clone(),
            open: opened,
        });
        if opened {
            explore(entries, work.clone(), open, false, &mut out);
        } else {
            let answered = entries
                .get(work.end..end)
                .unwrap_or_default()
                .iter()
                .any(|e| matches!(e, Entry::Agent(_)));
            out.extend(kept(entries, work.clone(), answered).map(Item::One));
        }
        explore(entries, work.end..end, open, false, &mut out);
        // Each plan the model sent is the whole list as it stood; a finished turn shows the last one only.
        let is_plan = |i: usize| entries.get(i).is_some_and(|e| matches!(e, Entry::Plan(_)));
        let plan = (u + 1..end).rev().find(|&i| is_plan(i));
        let tail = out.split_off(mark);
        out.extend(tail.into_iter().filter(|item| match item {
            Item::One(i) => !is_plan(*i) || Some(*i) == plan,
            _ => true,
        }));
    }
    out
}

/// The items of `range`, with calls that looked around put together; `live` for the turn still running, whose
/// groups a click closes rather than opens.
fn explore(
    entries: &[Entry],
    range: Range<usize>,
    open: &HashSet<String>,
    live: bool,
    out: &mut Vec<Item>,
) {
    let mut i = range.start;
    while i < range.end {
        let Some(upto) = entries.get(..range.end) else {
            break;
        };
        let end = exploring_run(upto, i);
        if end > i {
            let item = Item::Explored {
                range: i..end,
                open: false,
            };
            let clicked = key(entries, &item).is_some_and(|k| open.contains(&k));
            out.push(Item::Explored {
                range: i..end,
                open: live != clicked,
            });
            i = end;
        } else {
            if !entries.get(i).is_some_and(plan_call) {
                out.push(Item::One(i));
            }
            i += 1;
        }
    }
}

/// A call that only updated the plan: the plan it sent is drawn on its own, so the call needs no row. One that
/// failed keeps it, for its message.
fn plan_call(e: &Entry) -> bool {
    matches!(
        e,
        Entry::Tool {
            kind: Some(ToolKind::Think),
            subagent: false,
            status,
            ..
        } if *status != ToolCallStatus::Failed
    )
}

/// A finished turn's work: from its start to its last call or thought, when it holds two or more of them. What
/// follows is its answer. Updating the plan after answering does not end the work, and work with a call still
/// running, as one can be when a message was sent while the turn ran, is not folded.
fn work(entries: &[Entry], turn: Range<usize>) -> Option<Range<usize>> {
    let step = |e: &Entry| {
        matches!(e, Entry::Thought(_))
            || matches!(e, Entry::Tool { kind, subagent, .. }
                if *subagent || *kind != Some(ToolKind::Think))
    };
    let last = turn
        .clone()
        .rev()
        .find(|&i| entries.get(i).is_some_and(&step))?;
    let work = turn.start..last + 1;
    let running = entries
        .get(work.clone())
        .unwrap_or_default()
        .iter()
        .any(|e| {
            matches!(
                e,
                Entry::Tool {
                    status: ToolCallStatus::Pending | ToolCallStatus::InProgress,
                    ..
                }
            )
        });
    let steps = entries
        .get(work.clone())
        .unwrap_or_default()
        .iter()
        .filter(|e| step(e))
        .count();
    (steps >= 2 && !running).then_some(work)
}

/// What a closed turn's work keeps in sight: everything but the calls that went well, the thoughts, earlier plans
/// and the text written along the way. Its last text stays too when no answer follows the work, as when the turn
/// was stopped or ended with a call, so the turn never loses what it said last; and so does a plan offered to be
/// carried out. A subagent stays as well, since its row is what opens its work, which one click should reach.
fn kept(entries: &[Entry], work: Range<usize>, answered: bool) -> impl Iterator<Item = usize> + '_ {
    let last = |want: fn(&Entry) -> bool| {
        work.clone()
            .rev()
            .find(|&i| entries.get(i).is_some_and(want))
    };
    let plan = last(|e| matches!(e, Entry::Plan(_)));
    let said = last(|e| matches!(e, Entry::Agent(_))).filter(|_| !answered);
    work.filter(move |&i| match entries.get(i) {
        Some(Entry::Tool {
            status, subagent, ..
        }) => *subagent || *status == ToolCallStatus::Failed,
        Some(Entry::Thought(_)) | None => false,
        Some(Entry::Agent(t)) => t.contains("<proposed_plan>") || Some(i) == said,
        Some(Entry::Plan(_)) => Some(i) == plan,
        Some(_) => true,
    })
}

/// The key a group is opened by: its first call's id, which stays as the group grows, or for work with no call,
/// where it starts. A thought, drawn on one line, opens by its key too.
pub fn key(entries: &[Entry], item: &Item) -> Option<String> {
    let (name, range) = match item {
        Item::One(i)
            if entries
                .get(*i)
                .is_some_and(|e| matches!(e, Entry::Thought(_))) =>
        {
            return Some(format!("thought:@{i}"))
        }
        Item::One(_) => return None,
        Item::Explored { range, .. } => ("explored", range),
        Item::Steps { range, .. } => ("steps", range),
    };
    let id = entries
        .get(range.clone())
        .unwrap_or_default()
        .iter()
        .find_map(|e| match e {
            Entry::Tool { id, .. } => Some(id.clone()),
            _ => None,
        });
    Some(format!(
        "{name}:{}",
        id.unwrap_or_else(|| format!("@{}", range.start))
    ))
}

/// What a turn's work did, counted, the work that changes things first: "2 edits, 5 commands, 8 reads".
pub fn work_counts(entries: &[Entry]) -> String {
    let mut n = [0usize; 9];
    for e in entries {
        let slot = match e {
            Entry::Tool { subagent: true, .. } => 3,
            Entry::Tool { kind, .. } => match kind {
                Some(ToolKind::Edit | ToolKind::Delete | ToolKind::Move) => 0,
                Some(ToolKind::Execute) => 1,
                Some(ToolKind::Read) => 4,
                Some(ToolKind::Search) => 5,
                Some(ToolKind::Fetch) => 6,
                // Updating the plan shows as the plan itself.
                Some(ToolKind::Think) => continue,
                _ => 2,
            },
            Entry::Agent(_) => 7,
            Entry::Thought(_) => 8,
            _ => continue,
        };
        if let Some(count) = n.get_mut(slot) {
            *count += 1;
        }
    }
    let names = [
        ("edit", "edits"),
        ("command", "commands"),
        ("other call", "other calls"),
        ("subagent", "subagents"),
        ("read", "reads"),
        ("search", "searches"),
        ("fetch", "fetches"),
        ("message", "messages"),
        ("thought", "thoughts"),
    ];
    n.iter()
        .zip(names)
        .filter(|(c, _)| **c > 0)
        .map(|(c, (one, many))| format!("{c} {}", if *c == 1 { one } else { many }))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A call that only looked around and did not fail: a read, a search, a fetch, or a shell command the agent marks
/// as only looking. A failure stays on its own line, where its message shows.
pub fn exploring(e: &Entry) -> bool {
    match e {
        Entry::Tool {
            kind,
            status,
            subagent: false,
            looks,
            ..
        } if *status != ToolCallStatus::Failed => {
            matches!(
                kind,
                Some(ToolKind::Read | ToolKind::Search | ToolKind::Fetch)
            ) || (*looks && *kind == Some(ToolKind::Execute))
        }
        _ => false,
    }
}

/// Where a run of looking calls starting at `i` ends, the thoughts between them included; `i` when there is none.
/// A run starts at its first call, so a second does not pull the first out of sight into a new group. A thought
/// after the last call is left out, so one being written shows as it comes; it joins the run as its one line
/// when the next call does, taking the row it had.
fn exploring_run(entries: &[Entry], i: usize) -> usize {
    if !entries.get(i).is_some_and(exploring) {
        return i;
    }
    let mut end = i;
    for (j, e) in entries.iter().enumerate().skip(i) {
        if exploring(e) {
            end = j + 1;
        } else if !matches!(e, Entry::Thought(_)) {
            break;
        }
    }
    end
}

/// What looking calls did, counted: "3 files, 2 searches, 1 command".
pub fn exploring_counts(entries: &[Entry]) -> String {
    let (mut files, mut searches, mut lists, mut commands, mut fetches) = (0, 0, 0, 0, 0);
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
                ToolKind::Execute => commands += 1,
                _ => {}
            }
        }
    }
    [
        (files, "file", "files"),
        (searches, "search", "searches"),
        (lists, "list", "lists"),
        (commands, "command", "commands"),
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
            looks: false,
            about: String::new(),
            diff: None,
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
    fn a_call_that_updated_the_plan_has_no_row_unless_it_failed() {
        let entries = vec![
            Entry::User("go".into()),
            call(
                "p",
                ToolKind::Think,
                "Update plan",
                ToolCallStatus::Completed,
            ),
            Entry::Plan(vec![]),
            call("q", ToolKind::Think, "Update plan", ToolCallStatus::Failed),
        ];
        assert_eq!(
            items(&entries, &HashSet::new(), false, Some(true)),
            [Item::One(0), Item::One(2), Item::One(3)]
        );
        // Ctrl+O shows every call.
        assert_eq!(items(&entries, &HashSet::new(), true, Some(true)).len(), 4);
    }

    #[test]
    fn commands_that_only_look_fold_with_the_reads_and_others_do_not() {
        let looking = |id: &str| {
            let mut e = call(
                id,
                ToolKind::Execute,
                "sed -n 1,9p a.rs",
                ToolCallStatus::Completed,
            );
            if let Entry::Tool { looks, .. } = &mut e {
                *looks = true;
            }
            e
        };
        let entries = vec![
            Entry::User("look".into()),
            looking("a"),
            read("b"),
            looking("c"),
            call(
                "d",
                ToolKind::Execute,
                "cargo test",
                ToolCallStatus::Completed,
            ),
        ];
        let items = items(&entries, &HashSet::new(), false, None);
        assert_eq!(
            items,
            [
                Item::One(0),
                Item::Explored {
                    range: 1..4,
                    open: false
                },
                Item::One(4)
            ]
        );
        assert_eq!(exploring_counts(&entries[1..4]), "1 file, 2 commands");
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
            items(&entries, &none, false, None),
            [
                Item::One(0),
                Item::Explored {
                    range: 1..4,
                    open: false
                },
                Item::One(4),
                Item::One(5),
                // A run starts at its first call: one call alone is a group too.
                Item::Explored {
                    range: 6..7,
                    open: false
                },
                Item::One(7),
            ]
        );
        assert_eq!(exploring_counts(&entries[1..4]), "1 file, 1 search");
        // Opened by its first call's id; Ctrl+O shows every entry on its own.
        let open = HashSet::from(["explored:a".to_string()]);
        assert!(matches!(
            items(&entries, &open, false, None)[1],
            Item::Explored { open: true, .. }
        ));
        assert_eq!(items(&entries, &none, true, None).len(), entries.len());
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
        let explored = |range| Item::Explored { range, open: false };
        assert_eq!(
            items(&entries, &HashSet::new(), false, None),
            [
                explored(0..1),
                Item::One(1),
                explored(2..3),
                Item::One(3),
                explored(4..5)
            ]
        );
    }

    #[test]
    fn the_running_turn_shows_its_groups_until_a_click_closes_one() {
        let entries = vec![
            Entry::User("before".into()),
            read("a"),
            Entry::Agent("ok".into()),
            Entry::User("look".into()),
            read("b"),
            Entry::Thought("then".into()),
            read("c"),
            Entry::Thought("and".into()),
        ];
        let open = |shown: Vec<Item>| -> Vec<(Range<usize>, bool)> {
            shown
                .into_iter()
                .filter_map(|i| match i {
                    Item::Explored { range, open } => Some((range, open)),
                    _ => None,
                })
                .collect()
        };
        // A finished turn's group stays closed; the running turn's shows its calls, the thought being written after.
        assert_eq!(
            open(items(&entries, &HashSet::new(), false, Some(true))),
            [(1..2, false), (4..7, true)]
        );
        let clicked = HashSet::from(["explored:b".to_string()]);
        assert_eq!(
            open(items(&entries, &clicked, false, Some(true))),
            [(1..2, false), (4..7, false)]
        );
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

    pub fn turn() -> Vec<Entry> {
        vec![
            Entry::User("fix it".into()),
            Entry::Thought("where".into()),
            read("a"),
            read("b"),
            Entry::Agent("now the fix".into()),
            call("e", ToolKind::Edit, "Edit a.rs", ToolCallStatus::Completed),
            call("x", ToolKind::Execute, "cargo test", ToolCallStatus::Failed),
            Entry::Error("model error".into()),
            call(
                "y",
                ToolKind::Execute,
                "cargo test",
                ToolCallStatus::Completed,
            ),
            Entry::Agent("fixed".into()),
        ]
    }

    #[test]
    fn a_finished_turns_work_is_one_line_above_its_answer() {
        let entries = turn();
        let none = HashSet::new();
        // While the turn runs, nothing is folded.
        let running = items(&entries, &none, false, Some(true));
        assert!(!running.iter().any(|i| matches!(i, Item::Steps { .. })));
        // Once it ended: the message, the work on one line, what stays in sight, the answer.
        let done = items(&entries, &none, false, Some(false));
        assert_eq!(
            done,
            [
                Item::One(0),
                Item::Steps {
                    range: 1..9,
                    open: false
                },
                Item::One(6),
                Item::One(7),
                Item::One(9),
            ]
        );
        assert_eq!(
            work_counts(&entries[1..9]),
            "1 edit, 2 commands, 2 reads, 1 message, 1 thought"
        );
        // An earlier turn is finished even while a later one runs; a view that never folds never does.
        let mut two = entries.clone();
        two.push(Entry::User("more".into()));
        two.push(read("c"));
        assert!(matches!(
            items(&two, &none, false, Some(true))[1],
            Item::Steps { .. }
        ));
        assert!(!items(&entries, &none, false, None)
            .iter()
            .any(|i| matches!(i, Item::Steps { .. })));
    }

    #[test]
    fn opened_work_shows_its_entries_with_looking_calls_together() {
        let entries = turn();
        let open = HashSet::from(["steps:a".to_string()]);
        let shown = items(&entries, &open, false, Some(false));
        assert_eq!(
            shown[..4],
            [
                Item::One(0),
                Item::Steps {
                    range: 1..9,
                    open: true
                },
                Item::One(1),
                Item::Explored {
                    range: 2..4,
                    open: false
                },
            ]
        );
        assert_eq!(shown.len(), 2 + 1 + 1 + 5 + 1);
    }

    #[test]
    fn a_turn_with_one_step_or_none_is_left_as_it_is() {
        let entries = vec![
            Entry::User("hi".into()),
            read("a"),
            Entry::Agent("hello".into()),
            Entry::User("thanks".into()),
            Entry::Agent("welcome".into()),
        ];
        let shown = items(&entries, &HashSet::new(), false, Some(false));
        assert_eq!(
            shown,
            [
                Item::One(0),
                Item::Explored {
                    range: 1..2,
                    open: false
                },
                Item::One(2),
                Item::One(3),
                Item::One(4)
            ]
        );
    }

    #[test]
    fn a_turn_ending_with_a_call_keeps_what_it_said_last() {
        let mut entries = vec![
            Entry::User("look".into()),
            read("a"),
            read("b"),
            Entry::Agent("the answer".into()),
            call(
                "s",
                ToolKind::Execute,
                "git status",
                ToolCallStatus::Completed,
            ),
        ];
        let none = HashSet::new();
        assert_eq!(
            items(&entries, &none, false, Some(false)),
            [
                Item::One(0),
                Item::Steps {
                    range: 1..5,
                    open: false
                },
                Item::One(3),
            ]
        );
        // Updating the plan after answering leaves the answer after the work, and the call itself has no row.
        entries[4] = call(
            "p",
            ToolKind::Think,
            "Update plan",
            ToolCallStatus::Completed,
        );
        assert_eq!(
            items(&entries, &none, false, Some(false))[1..],
            [
                Item::Steps {
                    range: 1..3,
                    open: false
                },
                Item::One(3),
            ]
        );
    }

    #[test]
    fn work_with_a_call_still_running_is_not_folded() {
        // A message sent while the turn ran ends the turn before it, whose command still runs.
        let entries = vec![
            Entry::User("start".into()),
            read("a"),
            call(
                "x",
                ToolKind::Execute,
                "npm test",
                ToolCallStatus::InProgress,
            ),
            Entry::User("and also".into()),
        ];
        let shown = items(&entries, &HashSet::new(), false, Some(true));
        assert!(!shown.iter().any(|i| matches!(i, Item::Steps { .. })));
    }

    #[test]
    fn a_closed_turn_keeps_its_latest_plan_and_a_plan_offered() {
        let entries = vec![
            Entry::User("plan it".into()),
            Entry::Plan(Vec::new()),
            read("a"),
            Entry::Plan(Vec::new()),
            Entry::Agent("<proposed_plan>do it</proposed_plan>".into()),
            read("b"),
            Entry::Agent("ok".into()),
        ];
        let shown = items(&entries, &HashSet::new(), false, Some(false));
        assert_eq!(
            shown,
            [
                Item::One(0),
                Item::Steps {
                    range: 1..6,
                    open: false
                },
                Item::One(3),
                Item::One(4),
                Item::One(6),
            ]
        );
    }

    #[test]
    fn a_closed_turn_shows_one_plan_however_often_it_was_sent() {
        // Plans sent after the last call, as the steps are marked done before the answer, are the turn's too.
        let entries = vec![
            Entry::User("release".into()),
            Entry::Plan(Vec::new()),
            read("a"),
            call("x", ToolKind::Execute, "poll", ToolCallStatus::Failed),
            read("b"),
            Entry::Plan(Vec::new()),
            Entry::Plan(Vec::new()),
            Entry::Agent("Released.".into()),
        ];
        let shown = items(&entries, &HashSet::new(), false, Some(false));
        assert_eq!(
            shown,
            [
                Item::One(0),
                Item::Steps {
                    range: 1..5,
                    open: false
                },
                Item::One(3),
                Item::One(6),
                Item::One(7),
            ]
        );
    }

    #[test]
    fn a_closed_turn_keeps_its_subagents_in_sight() {
        let mut sub = call("s", ToolKind::Other, "Explore", ToolCallStatus::Completed);
        if let Entry::Tool { subagent, .. } = &mut sub {
            *subagent = true;
        }
        let entries = vec![
            Entry::User("look into it".into()),
            read("a"),
            sub,
            call("c", ToolKind::Execute, "ls", ToolCallStatus::Completed),
            Entry::Agent("found it".into()),
        ];
        let shown = items(&entries, &HashSet::new(), false, Some(false));
        assert_eq!(
            shown,
            [
                Item::One(0),
                Item::Steps {
                    range: 1..4,
                    open: false
                },
                Item::One(2),
                Item::One(4),
            ]
        );
    }
}
