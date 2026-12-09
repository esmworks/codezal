//! What compaction summarises and what it keeps, and what the summariser is given.
//!
//! Compaction keeps the most recent part of the history as it is and replaces everything before it with a
//! summary. The cut is made by size, not at the last user message: a long run of tool calls after one request is
//! exactly what fills the context, and cutting at the request would keep all of it. Sizes are estimated from text
//! length, since no tokenizer is at hand; the estimate only has to be good enough to choose a cut.
//!
//! The summariser gets the summarised part as one written-out transcript rather than as a conversation to
//! continue: a model handed a conversation tends to carry on with the task instead of describing it, and a
//! transcript needs no tool definitions and cannot break the pairing of calls and results. A summary from an
//! earlier compaction is not part of the transcript; the summariser is asked to update it, so that what it says
//! is carried forward rather than condensed again at every compaction.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use codezal_providers::{Item, Part};

/// Tokens counted for a picture; providers charge roughly this for a typical screenshot.
const IMAGE_TOKENS: usize = 1500;

/// Tokens counted for a page of a PDF: providers give the model each page's text and a picture of it.
const PDF_PAGE_TOKENS: usize = 3000;

pub fn text_tokens(s: &str) -> usize {
    s.len().div_ceil(4)
}

fn parts_tokens(parts: &[Part]) -> usize {
    parts
        .iter()
        .map(|p| match p {
            Part::Text { text } => text_tokens(text),
            Part::Image { .. } => IMAGE_TOKENS,
            Part::Document { data, .. } => pdf_pages(data) * PDF_PAGE_TOKENS,
        })
        .sum()
}

/// A PDF's pages, counted by their page objects. A PDF that keeps them in compressed streams shows none, and is
/// taken to have a page for each 50 KB.
fn pdf_pages(data: &str) -> usize {
    use base64::Engine;
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.trim()) else {
        return 1;
    };
    let pages = [b"/Type /Page".as_slice(), b"/Type/Page".as_slice()]
        .iter()
        .map(|mark| {
            bytes
                .windows(mark.len() + 1)
                .filter(|w| w.starts_with(mark) && w.last() != Some(&b's'))
                .count()
        })
        .sum::<usize>();
    if pages > 0 {
        pages
    } else {
        bytes.len() / 50_000 + 1
    }
}

/// A picture or document as a transcript names it.
fn media_name(p: &Part) -> Option<String> {
    match p {
        Part::Text { .. } => None,
        Part::Image { .. } => Some("[picture]".into()),
        Part::Document { name, .. } => Some(format!("[PDF {name}]")),
    }
}

/// A rough token count of one item.
pub fn estimate(item: &Item) -> usize {
    match item {
        Item::User { content, .. } => parts_tokens(content),
        Item::Assistant { text } => text_tokens(text),
        Item::Summary {
            text,
            request,
            read_files,
            changed_files,
            ..
        } => {
            text_tokens(text)
                + request.as_deref().map_or(0, text_tokens)
                + read_files
                    .iter()
                    .chain(changed_files)
                    .map(|f| text_tokens(f) + 1)
                    .sum::<usize>()
        }
        Item::ToolCall {
            name, arguments, ..
        } => text_tokens(name) + text_tokens(arguments),
        Item::ToolResult { output, images, .. } => text_tokens(output) + parts_tokens(images),
        Item::Reasoning {
            text,
            signature,
            redacted,
        } => {
            text_tokens(text)
                + signature.as_deref().map_or(0, text_tokens)
                + redacted.as_deref().map_or(0, text_tokens)
        }
    }
}

/// For each index, whether the history can be cut before it: every tool result from there on has its call from
/// there on too. A cut that kept a result without its call would be refused by every API; this rules out cuts on
/// a result and between calls made in one response, whose results follow all of them.
fn cut_points(items: &[Item]) -> Vec<bool> {
    let mut ok = vec![false; items.len()];
    let mut waiting: HashSet<&str> = HashSet::new();
    for (item, slot) in items.iter().zip(ok.iter_mut()).rev() {
        match item {
            Item::ToolResult { call_id, .. } => {
                waiting.insert(call_id);
            }
            Item::ToolCall { call_id, .. } => {
                waiting.remove(call_id.as_str());
            }
            _ => {}
        }
        *slot = waiting.is_empty();
    }
    ok
}

/// The items without reasoning blocks. Kept items lose theirs at a compaction: Anthropic checks each block
/// against the conversation before it, which the summary has just replaced.
pub fn without_reasoning(items: &[Item]) -> Vec<Item> {
    items
        .iter()
        .filter(|i| !matches!(i, Item::Reasoning { .. }))
        .cloned()
        .collect()
}

/// Where to cut so that about `keep_tokens` of the newest items are kept: the items from the returned index on
/// stay, the ones before it are summarised. At least one item is always summarised; `None` when there is no
/// place to cut.
pub fn split_point(items: &[Item], keep_tokens: usize) -> Option<usize> {
    if items.len() < 2 {
        return None;
    }
    let mut kept = 0;
    let mut start = items.len();
    while start > 1 {
        let Some(item) = items.get(start - 1) else {
            break;
        };
        let t = estimate(item);
        if kept + t > keep_tokens {
            break;
        }
        kept += t;
        start -= 1;
    }
    // Keep less rather than more: a cut that keeps too much may not fix an overflow.
    let ok = cut_points(items);
    // Every index asked about is below `items.len()`, which is the length of `ok`.
    let can_cut = |i: &usize| ok.get(*i).copied().unwrap_or(false);
    (start..items.len())
        .find(can_cut)
        .or_else(|| (1..start).rev().find(can_cut))
}

/// The user's text of a message, with pictures and documents named rather than shown.
fn user_text(content: &[Part]) -> String {
    content
        .iter()
        .map(|p| match p {
            Part::Text { text } => text.clone(),
            _ => media_name(p).unwrap_or_default(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `text` with its middle left out when it is longer than `head + tail` characters. The end is kept as well as
/// the start because that is where a command's error or a test's verdict usually is.
pub fn clip_middle(text: &str, head: usize, tail: usize) -> String {
    let count = text.chars().count();
    if count <= head + tail {
        return text.to_string();
    }
    let start_end = text.char_indices().nth(head).map_or(text.len(), |(i, _)| i);
    let tail_start = if tail == 0 {
        text.len()
    } else {
        text.char_indices()
            .nth(count - tail)
            .map_or(text.len(), |(i, _)| i)
    };
    format!(
        "{}\n[… {} characters left out …]\n{}",
        &text[..start_end],
        count - head - tail,
        &text[tail_start..]
    )
}

/// How much of an exchange the transcript shows; each level leaves out more, and the last leaves it out whole.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Detail {
    /// Everything, with long texts, tool inputs and outputs shortened.
    Full,
    /// The conversation and the tools used, without tool outputs.
    NoOutputs,
    /// Only what the user asked.
    Requests,
    Omitted,
}

impl Detail {
    fn next(self) -> Detail {
        match self {
            Detail::Full => Detail::NoOutputs,
            Detail::NoOutputs => Detail::Requests,
            Detail::Requests | Detail::Omitted => Detail::Omitted,
        }
    }
}

/// Writes one exchange (a user message and what followed it) at the given level of detail.
fn render(items: &[Item], detail: Detail) -> String {
    let (text_room, input_room, output_room) = match detail {
        Detail::Full => (4000, 500, 1000),
        Detail::NoOutputs => (1000, 100, 0),
        Detail::Requests => (500, 0, 0),
        Detail::Omitted => return String::new(),
    };
    let mut out = String::new();
    let mut steps = 0;
    for item in items {
        let line = match item {
            Item::User { content, .. } => {
                format!(
                    "[user]\n{}",
                    clip_middle(&user_text(content), text_room, text_room)
                )
            }
            _ if detail == Detail::Requests => {
                steps += 1;
                continue;
            }
            Item::Assistant { text } => {
                format!("[assistant]\n{}", clip_middle(text, text_room, text_room))
            }
            Item::ToolCall {
                name, arguments, ..
            } => format!(
                "[tool call] {name} {}",
                clip_middle(arguments, input_room, input_room)
            ),
            Item::ToolResult {
                output,
                is_error,
                images,
                ..
            } => {
                let label = if *is_error {
                    "tool error"
                } else {
                    "tool result"
                };
                if detail == Detail::NoOutputs {
                    // An error is short and says what went wrong, which matters more than what a read returned.
                    if *is_error {
                        format!("[{label}] {}", clip_middle(output, 150, 150))
                    } else {
                        format!("[{label} left out]")
                    }
                } else {
                    let pictures: String = images
                        .iter()
                        .filter_map(media_name)
                        .map(|n| format!("\n{n}"))
                        .collect();
                    format!(
                        "[{label}]\n{}{pictures}",
                        clip_middle(output, output_room, output_room)
                    )
                }
            }
            Item::Summary { .. } | Item::Reasoning { .. } => continue,
        };
        out.push_str(&line);
        out.push_str("\n\n");
    }
    if steps > 0 {
        out.push_str(&format!("[{steps} assistant and tool steps left out]\n\n"));
    }
    out
}

/// Size from which a long exchange is cut in parts that lose detail separately: one request followed by a
/// hundred tool calls would otherwise lose every output at once, the newest with the oldest.
const PART_TOKENS: usize = 8000;

/// The items grouped into exchanges, each starting at a user message (the first may start without one), and
/// long ones in parts of about `PART_TOKENS`; only the first part of an exchange holds its user message.
fn exchanges(items: &[Item]) -> Vec<&[Item]> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut size = 0;
    for (i, item) in items.iter().enumerate() {
        if i > start && (matches!(item, Item::User { .. }) || size >= PART_TOKENS) {
            if let Some(part) = items.get(start..i) {
                out.push(part);
            }
            start = i;
            size = 0;
        }
        size += estimate(item);
    }
    if let Some(part) = items.get(start..).filter(|p| !p.is_empty()) {
        out.push(part);
    }
    out
}

/// The summarised items written out as a transcript of about `budget_tokens` at most. When the whole of it is
/// larger, parts lose detail a level at a time, oldest first, and no part loses a second level before every
/// older one has lost the first: what happened long ago fades before anything recent does. A part that holds a
/// user message keeps at least that message, and goes entirely only when everything else has gone and it still
/// does not fit; the newest part never goes. Summaries and reasoning are not part of it.
pub fn transcript(items: &[Item], budget_tokens: usize) -> String {
    let groups = exchanges(items);
    // Each part with its detail level and its text at that level.
    let mut parts: Vec<(&[Item], Detail, String)> = groups
        .into_iter()
        .map(|g| (g, Detail::Full, render(g, Detail::Full)))
        .collect();
    let mut total: usize = parts.iter().map(|p| text_tokens(&p.2)).sum();
    let last = parts.len().saturating_sub(1);
    // First requests are spared; only when that is not enough may older ones go too.
    for spare_requests in [true, false] {
        let cap = |i: usize, group: &[Item]| {
            let asks = matches!(group.first(), Some(Item::User { .. }));
            if i == last || (spare_requests && asks) {
                Detail::Requests
            } else {
                Detail::Omitted
            }
        };
        while total > budget_tokens {
            // The oldest part among those with the most detail left.
            let Some(i) = parts
                .iter()
                .enumerate()
                .filter(|(i, p)| p.1 < cap(*i, p.0))
                .min_by_key(|(i, p)| (p.1, *i))
                .map(|(i, _)| i)
            else {
                break;
            };
            let Some(part) = parts.get_mut(i) else {
                break;
            };
            part.1 = part.1.next();
            total -= text_tokens(&part.2);
            part.2 = render(part.0, part.1);
            total += text_tokens(&part.2);
        }
    }
    // Parts left out are marked where they were, a run of them at a time.
    let mut out = String::new();
    let mut omitted = 0;
    for (_, d, t) in parts {
        if d == Detail::Omitted {
            omitted += 1;
            continue;
        }
        if omitted > 0 {
            out.push_str(&format!(
                "[{omitted} parts of the conversation left out]\n\n"
            ));
            omitted = 0;
        }
        out.push_str(&t);
    }
    out.trim_end().to_string()
}

/// About how many tokens a request carries besides the history: the system prompt and the tool definitions.
pub fn overhead_tokens(system: &str, tools: &[codezal_providers::ToolSpec]) -> usize {
    text_tokens(system) + serde_json::to_string(tools).map_or(0, |t| text_tokens(&t))
}

/// The summary an earlier compaction left at the start of the history, if any.
pub fn previous_summary(items: &[Item]) -> Option<&str> {
    match items.first() {
        Some(Item::Summary { text, .. }) => Some(text),
        _ => None,
    }
}

/// The request still being worked on when the history is cut at `split` inside its turn, word for word: the
/// last user message before the cut, or, when there is none because an earlier cut in the same turn already
/// took it, the request the summary at the start carries. The kept part otherwise starts in the middle of the
/// work for that request, which would survive only as the summariser retold it.
///
/// `None` when that turn is over: the kept part holds a user message (a newer request, or a message added while
/// the turn ran), or the history ends with an answer rather than a tool call or result, as it does between
/// turns. An answered request carried as in progress would have the model do it again.
pub fn request_in_progress(items: &[Item], split: usize) -> Option<String> {
    let kept = items.get(split..).filter(|k| !k.is_empty())?;
    if kept.iter().any(|i| matches!(i, Item::User { .. }))
        || matches!(items.last(), Some(Item::Assistant { .. }))
    {
        return None;
    }
    items.iter().take(split).rev().find_map(|item| match item {
        Item::User { content, .. } => Some(clip_middle(&user_text(content), 3000, 1000)),
        Item::Summary { request, .. } => request.clone(),
        _ => None,
    })
}

/// The snapshot the turn that runs on past a cut at `split` began with: the checkpoint of the last user message
/// before the cut, or, when an earlier cut in the same turn already took that message, the one the summary at
/// the start carries. `None` when the kept part holds a user message, so that the turn before it is over (its
/// changes are then in the file lists already), or when the turn has no snapshot.
pub fn turn_checkpoint(items: &[Item], split: usize) -> Option<String> {
    let kept = items.get(split..).unwrap_or_default();
    if kept.iter().any(|i| matches!(i, Item::User { .. })) {
        return None;
    }
    items
        .iter()
        .take(split)
        .rev()
        .find_map(|item| match item {
            Item::User { checkpoint, .. } => Some(checkpoint.clone()),
            Item::Summary {
                turn_checkpoint, ..
            } => Some(turn_checkpoint.clone()),
            _ => None,
        })
        .flatten()
}

/// Whether the items before a cut hold anything besides an earlier summary; summarising only that summary
/// would free nothing.
pub fn anything_to_summarise(summarised: &[Item]) -> bool {
    summarised
        .iter()
        .any(|i| !matches!(i, Item::Summary { .. } | Item::Reasoning { .. }))
}

/// Entries each file list keeps at most; the files touched longest ago go first.
const MAX_FILES: usize = 100;
/// Tools whose `path` argument names a file they read, and ones whose `path` names a file they change.
const READING_TOOLS: [&str; 1] = ["read"];
const CHANGING_TOOLS: [&str; 2] = ["write", "edit"];

/// The files read and the files changed over the session up to the end of `items`: the lists of the summary at
/// its start, if any, followed by the paths of the reads, writes and edits among the items that succeeded. Each
/// list is ordered by when a file was last touched, oldest first, and a changed file is not listed as read.
///
/// `turn_changes` adds, by the snapshot each user message began its turn with (or the summary at the start, for
/// the turn it was made in the middle of), the files that turn changed by any means, so that what a command such as a formatter, a code generator or `git checkout` changed is listed
/// as well. They count as touched at the end of their turn, since when during it is not known. Paths under `cwd`
/// are compared relative to it, so that one file named two ways is listed once.
pub fn files_touched(
    items: &[Item],
    turn_changes: &HashMap<String, Vec<String>>,
    cwd: &Path,
) -> (Vec<String>, Vec<String>) {
    let (mut read, mut changed, mut turn) = match items.first() {
        Some(Item::Summary {
            read_files,
            changed_files,
            turn_checkpoint,
            ..
        }) => (
            read_files.clone(),
            changed_files.clone(),
            turn_checkpoint.as_ref(),
        ),
        _ => (Vec::new(), Vec::new(), None),
    };
    let failed: HashSet<&str> = items
        .iter()
        .filter_map(|i| match i {
            Item::ToolResult {
                call_id,
                is_error: true,
                ..
            } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    let answered: HashSet<&str> = items
        .iter()
        .filter_map(|i| match i {
            Item::ToolResult { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    let same = |a: &str, b: &str| same_file(a, b, cwd);
    let touch = |list: &mut Vec<String>, path: &str| {
        list.retain(|p| !same(p, path));
        list.push(path.to_string());
    };
    let end_of_turn = |changed: &mut Vec<String>, turn: Option<&String>| {
        for path in turn.and_then(|t| turn_changes.get(t)).into_iter().flatten() {
            touch(changed, path);
        }
    };
    for item in items {
        if let Item::User { checkpoint, .. } = item {
            end_of_turn(&mut changed, turn);
            turn = checkpoint.as_ref();
            continue;
        }
        let Item::ToolCall {
            call_id,
            name,
            arguments,
        } = item
        else {
            continue;
        };
        if failed.contains(call_id.as_str()) || !answered.contains(call_id.as_str()) {
            continue;
        }
        let Some(path) = serde_json::from_str::<serde_json::Value>(arguments)
            .ok()
            .and_then(|v| v.get("path")?.as_str().map(str::to_string))
            .filter(|p| !p.trim().is_empty())
        else {
            continue;
        };
        if READING_TOOLS.contains(&name.as_str()) {
            touch(&mut read, &path);
        } else if CHANGING_TOOLS.contains(&name.as_str()) {
            touch(&mut changed, &path);
        }
    }
    end_of_turn(&mut changed, turn);
    read.retain(|p| !changed.iter().any(|c| same(c, p)));
    for list in [&mut read, &mut changed] {
        let extra = list.len().saturating_sub(MAX_FILES);
        list.drain(..extra);
    }
    (read, changed)
}

/// Whether `a` and `b` name the same file: the same text once a leading `./`, and `cwd` for a path under it,
/// are taken off.
fn same_file(a: &str, b: &str, cwd: &Path) -> bool {
    let plain = |p: &str| -> String {
        let p = p.strip_prefix("./").unwrap_or(p);
        Path::new(p)
            .strip_prefix(cwd)
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_else(|_| p.to_string())
    };
    a == b || plain(a) == plain(b)
}

/// The instructions for the summariser's system prompt.
pub const SUMMARISER_SYSTEM: &str = "You turn transcripts of coding sessions into working notes for the \
assistant that will continue the session with nothing but those notes. Reply with the notes only. Do not \
answer the user, carry on with the task, or call tools.";

const NOTES_FORMAT: &str = "Write the notes under these headings, in this order, as short bullet points; leave a \
heading out when there is nothing under it:

## Task
What the user wants overall, in their terms.

## Requirements
Constraints, preferences and corrections the user gave. Keep their exact words where wording matters.

## Decisions
What was decided and why, including approaches tried and given up.

## State of the work
- Finished: what is done and works.
- Underway: what is half done, and where it stands.
- Stuck: failures, errors and open questions.

## Next steps
In order, the first one being what to do right away.

## Files
The files that matter for what is left, each with a few words on why. Not every file that was opened.

## Details to keep
Anything else the work cannot go on without: exact commands, error messages, identifiers, values, URLs, and \
the state of version control (uncommitted changes, branches, what was pushed).

Rules: keep paths, names, error messages and numbers exactly as they appear. Copy any request of the user that \
is not yet answered word for word. Leave out project instructions and environment details, which the assistant \
gets again anyway. Do not mention that this is a summary.";

/// The one message the summariser gets: the earlier notes if any, the transcript, and what to do with them.
/// `focus` is what the user asked the notes to concentrate on, when they asked for the compaction.
pub fn summary_request(previous: Option<&str>, transcript: &str, focus: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(previous) = previous {
        out.push_str("<earlier-notes>\n");
        out.push_str(previous.trim());
        out.push_str("\n</earlier-notes>\n\n");
    }
    out.push_str("<transcript>\n");
    out.push_str(transcript);
    out.push_str("\n</transcript>\n\n");
    if previous.is_some() {
        out.push_str(
            "The earlier notes cover the session before this transcript. Write one new set of notes that \
covers both: keep what still holds, add what the transcript adds, move work that is now done to Finished, \
replace the next steps, and drop what no longer matters. Where they disagree, the transcript is newer and \
wins.\n\n",
        );
    } else {
        out.push_str("Write notes on this session.\n\n");
    }
    out.push_str(NOTES_FORMAT);
    if let Some(focus) = focus.map(str::trim).filter(|f| !f.is_empty()) {
        out.push_str("\n\nThe user asked the notes to concentrate on this: ");
        out.push_str(focus);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pdf_counts_by_its_pages() {
        use base64::Engine;
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let three =
            b"%PDF-1.4 <</Type /Pages /Count 3>> <</Type /Page>> <</Type/Page>> <</Type /Page >>";
        assert_eq!(pdf_pages(&b64(three)), 3);
        assert_eq!(pdf_pages(&b64(&[b'x'; 120_000])), 3);
        let doc = Part::Document {
            mime_type: "application/pdf".into(),
            data: b64(three),
            name: "a.pdf".into(),
        };
        assert_eq!(parts_tokens(&[doc]), 3 * PDF_PAGE_TOKENS);
    }

    fn user(t: &str) -> Item {
        Item::user_text(t)
    }
    fn call(id: &str) -> Item {
        Item::ToolCall {
            call_id: id.into(),
            name: "read".into(),
            arguments: "{}".into(),
        }
    }
    fn result(id: &str, size: usize) -> Item {
        Item::ToolResult {
            call_id: id.into(),
            output: "x".repeat(size),
            is_error: false,
            images: Vec::new(),
        }
    }

    #[test]
    fn cuts_inside_a_long_turn_without_orphaning_results() {
        // One request followed by many tool calls: the old cut at the last user message kept all of it.
        let mut items = vec![user("do it")];
        for i in 0..10 {
            items.push(call(&format!("c{i}")));
            items.push(result(&format!("c{i}"), 4000));
        }
        let split = split_point(&items, 2500).unwrap();
        assert!(split > 1, "{split}");
        assert!(matches!(items[split], Item::ToolCall { .. }));
        let kept: usize = items[split..].iter().map(estimate).sum();
        assert!(kept <= 2500, "{kept}");
    }

    #[test]
    fn never_splits_calls_made_together() {
        let items = vec![
            user("a"),
            Item::Assistant {
                text: "two reads".into(),
            },
            call("a"),
            call("b"),
            result("a", 40),
            result("b", 40),
        ];
        // A budget that would start at the second call or a result moves to a whole group.
        for keep in 0..60 {
            let s = split_point(&items, keep).unwrap();
            assert!(!matches!(items[s], Item::ToolResult { .. }));
            assert!(s != 3, "keep {keep} cut between calls made together");
        }
        assert_eq!(split_point(&[user("only")], 10), None);

        // Reasoning between calls of one response does not open a place to cut either.
        let reasoning = || Item::Reasoning {
            text: String::new(),
            signature: Some("s".into()),
            redacted: None,
        };
        let items = vec![
            user("a"),
            reasoning(),
            call("a"),
            reasoning(),
            call("b"),
            result("a", 40),
            result("b", 40),
        ];
        assert_eq!(
            cut_points(&items),
            [true, true, true, false, false, false, false]
        );
        assert_eq!(without_reasoning(&items).len(), 5);
    }

    #[test]
    fn summarises_at_least_one_item_even_when_everything_would_fit() {
        let items = vec![user("a"), Item::Assistant { text: "b".into() }];
        assert_eq!(split_point(&items, 1_000_000), Some(1));
    }

    #[test]
    fn clipping_keeps_both_ends_and_respects_characters() {
        let text = format!("{}MIDDLE{}", "ğ".repeat(10), "ü".repeat(10));
        let out = clip_middle(&text, 10, 10);
        assert!(
            out.starts_with(&"ğ".repeat(10)) && out.ends_with(&"ü".repeat(10)),
            "{out}"
        );
        assert!(out.contains("6 characters left out"), "{out}");
        assert_eq!(clip_middle("short", 3, 3), "short");
        assert!(clip_middle("abcdefgh", 2, 0).starts_with("ab\n"));
    }

    #[test]
    fn the_transcript_shows_every_kind_of_item_and_leaves_out_summaries_and_reasoning() {
        let items = vec![
            Item::summary("old notes"),
            Item::User {
                content: vec![
                    Part::Text {
                        text: "fix the build".into(),
                    },
                    Part::Image {
                        mime_type: "image/png".into(),
                        data: "AAAA".into(),
                    },
                ],
                checkpoint: None,
            },
            Item::Reasoning {
                text: "secret thoughts".into(),
                signature: None,
                redacted: None,
            },
            Item::Assistant {
                text: "looking".into(),
            },
            Item::ToolCall {
                call_id: "a".into(),
                name: "bash".into(),
                arguments: r#"{"command":"cargo build"}"#.into(),
            },
            Item::ToolResult {
                call_id: "a".into(),
                output: format!("{}error[E0308]: mismatched types", "warning\n".repeat(1000)),
                is_error: true,
                images: Vec::new(),
            },
        ];
        let t = transcript(&items, 1_000_000);
        assert!(
            !t.contains("old notes") && !t.contains("secret thoughts"),
            "{t}"
        );
        assert!(t.contains("[user]\nfix the build\n[picture]"), "{t}");
        assert!(
            t.contains("[tool call] bash {\"command\":\"cargo build\"}"),
            "{t}"
        );
        // The error at the end of a long output survives the clipping.
        assert!(
            t.contains("[tool error]") && t.ends_with("mismatched types"),
            "{t}"
        );
        assert!(t.len() < 3000, "{}", t.len());
    }

    #[test]
    fn the_transcript_fades_old_exchanges_first_and_keeps_the_newest_request() {
        let mut items = Vec::new();
        for n in 0..6 {
            items.push(user(&format!("request {n}")));
            items.push(Item::Assistant {
                text: format!("answer {n}"),
            });
            items.push(call(&format!("c{n}")));
            items.push(result(&format!("c{n}"), 3000));
        }
        let full = transcript(&items, 1_000_000);
        assert!(!full.contains("left out]"), "{full}");

        // Room for a little less than everything: the oldest outputs go first, the newest stay whole.
        let t = transcript(&items, text_tokens(&full) - 200);
        assert!(t.contains("request 0\n\n[assistant]\nanswer 0\n\n[tool call] read {}\n\n[tool result left out]"), "{t}");
        assert!(t.ends_with(&"x".repeat(1000)), "{t}");

        // Every older exchange gives up its outputs before any loses its answers.
        let t = transcript(&items, 300);
        assert!(!t.contains(&"x".repeat(100)), "{t}");
        assert!(t.contains("answer 5"), "{t}");

        // Short of room, every request stays after all else has gone.
        let t = transcript(&items, 92);
        assert!((0..6).all(|n| t.contains(&format!("request {n}"))), "{t}");
        assert!(!t.contains("answer"), "{t}");

        // With almost no room, old requests go too, oldest first, and the newest one is still there.
        let t = transcript(&items, 5);
        assert!(
            t.starts_with("[5 parts of the conversation left out]"),
            "{t}"
        );
        assert!(t.contains("request 5") && !t.contains("request 4"), "{t}");
        assert!(t.contains("[3 assistant and tool steps left out]"), "{t}");
    }

    #[test]
    fn carries_the_request_whose_work_is_cut_in_two() {
        let items = vec![
            user("first"),
            Item::Assistant {
                text: "done".into(),
            },
            user("second"),
            call("a"),
            result("a", 10),
        ];
        // Cut at the call or its answer: the second request's work goes on in the kept part.
        assert_eq!(request_in_progress(&items, 3).as_deref(), Some("second"));
        assert_eq!(request_in_progress(&items, 4).as_deref(), Some("second"));
        // A newer request in the kept part means the one before the cut was answered, at the cut or after it.
        assert_eq!(request_in_progress(&items, 2), None);
        assert_eq!(request_in_progress(&items, 1), None);
        // Nothing kept, or no request before the cut.
        assert_eq!(request_in_progress(&items, 5), None);
        assert_eq!(request_in_progress(&items[3..], 1), None);
        // Between turns the history ends with the answer: the turn is over even with only its end kept.
        let mut answered = items.clone();
        answered.push(Item::Assistant {
            text: "all done".into(),
        });
        assert_eq!(request_in_progress(&answered, 5), None);

        // A second cut in the same turn finds no user message before it; the first cut's summary has the request.
        let after_first_cut = vec![
            Item::Summary {
                text: "notes".into(),
                request: Some("second".into()),
                read_files: Vec::new(),
                changed_files: Vec::new(),
                turn_checkpoint: None,
            },
            call("a"),
            result("a", 10),
            call("b"),
            result("b", 10),
        ];
        assert_eq!(
            request_in_progress(&after_first_cut, 3).as_deref(),
            Some("second")
        );
        // Once the user writes again, the old request is no longer the one in progress.
        let mut next_turn = after_first_cut.clone();
        next_turn.push(user("third"));
        assert_eq!(request_in_progress(&next_turn, 5), None);
        assert!(!anything_to_summarise(&after_first_cut[..1]));
        assert!(anything_to_summarise(&after_first_cut[..2]));
    }

    #[test]
    fn a_long_turn_fades_in_parts_oldest_first() {
        let mut items = vec![user("one long request")];
        for n in 0..30 {
            items.push(call(&format!("c{n}")));
            items.push(result(&format!("c{n}"), 3000));
        }
        let t = transcript(&items, 6000);
        // The newest outputs are still there while the oldest are gone, and the request survives.
        assert!(t.contains("one long request"), "{t}");
        assert!(t.ends_with(&"x".repeat(1000)), "{t}");
        assert!(t.contains("[tool result left out]"), "{t}");

        // So tight that whole parts go: the request's part stays, the steps after it go, where they were.
        let t = transcript(&items, 30);
        assert!(t.starts_with("[user]\none long request"), "{t}");
        assert!(t.contains("parts of the conversation left out]"), "{t}");
        assert!(t.ends_with("steps left out]"), "{t}");
    }

    #[test]
    fn file_lists_carry_over_and_count_only_calls_that_worked() {
        let tool = |id: &str, name: &str, path: &str| Item::ToolCall {
            call_id: id.into(),
            name: name.into(),
            arguments: serde_json::json!({ "path": path }).to_string(),
        };
        let failed = |id: &str| Item::ToolResult {
            call_id: id.into(),
            output: "no such file".into(),
            is_error: true,
            images: Vec::new(),
        };
        let items = vec![
            Item::Summary {
                text: "notes".into(),
                request: None,
                read_files: vec!["old.rs".into(), "lib.rs".into()],
                changed_files: vec!["done.rs".into()],
                turn_checkpoint: None,
            },
            tool("1", "read", "a.rs"),
            result("1", 5),
            tool("2", "edit", "lib.rs"),
            result("2", 5),
            tool("3", "read", "missing.rs"),
            failed("3"),
            tool("4", "bash", "ignored"),
            result("4", 5),
            tool("5", "write", "done.rs"),
            result("5", 5),
            tool("6", "read", "old.rs"),
            result("6", 5),
            // Never answered, for example cut off by a cancel.
            tool("7", "write", "half.rs"),
        ];
        let (read, changed) = files_touched(&items, &HashMap::new(), Path::new("/p"));
        // `lib.rs` was changed, so it is no longer only read; touching a file again moves it to the end.
        assert_eq!(read, ["a.rs", "old.rs"]);
        assert_eq!(changed, ["lib.rs", "done.rs"]);

        let mut many = Vec::new();
        for n in 0..(MAX_FILES + 5) {
            many.push(tool(&n.to_string(), "read", &format!("f{n}")));
            many.push(result(&n.to_string(), 1));
        }
        let (read, _) = files_touched(&many, &HashMap::new(), Path::new("/p"));
        assert_eq!(read.len(), MAX_FILES);
        assert_eq!(read[0], "f5");
    }

    #[test]
    fn files_a_turn_changed_by_any_means_count_as_changed_at_its_end() {
        let tool = |id: &str, name: &str, path: &str| Item::ToolCall {
            call_id: id.into(),
            name: name.into(),
            arguments: serde_json::json!({ "path": path }).to_string(),
        };
        let user = |snapshot: Option<&str>| Item::User {
            content: vec![Part::Text { text: "go".into() }],
            checkpoint: snapshot.map(str::to_string),
        };
        let items = vec![
            user(Some("s1")),
            tool("1", "read", "a.rs"),
            result("1", 5),
            tool("2", "edit", "/p/b.rs"),
            result("2", 5),
            tool("3", "bash", "ignored"),
            result("3", 5),
            user(None),
            tool("4", "read", "c.rs"),
            result("4", 5),
            user(Some("s3")),
            tool("5", "read", "./d.rs"),
            result("5", 5),
        ];
        let turns = HashMap::from([
            // The command of the first turn regenerated `gen.rs` and reformatted the file it had read.
            (
                "s1".to_string(),
                vec!["b.rs".to_string(), "gen.rs".into(), "a.rs".into()],
            ),
            // A turn with no snapshot of its end is not in the map; this one's end changed nothing it read.
            ("s3".to_string(), vec!["e.rs".to_string()]),
        ]);
        let (read, changed) = files_touched(&items, &turns, Path::new("/p"));
        // `/p/b.rs` and `b.rs` are one file, listed once, where it was last touched; `a.rs` is no longer only read.
        assert_eq!(changed, ["b.rs", "gen.rs", "a.rs", "e.rs"]);
        assert_eq!(read, ["c.rs", "./d.rs"]);
    }

    #[test]
    fn a_turn_cut_in_the_middle_keeps_its_snapshot_in_the_summary() {
        let user = |snapshot: Option<&str>| Item::User {
            content: vec![Part::Text { text: "go".into() }],
            checkpoint: snapshot.map(str::to_string),
        };
        let call = |id: &str| Item::ToolCall {
            call_id: id.into(),
            name: "bash".into(),
            arguments: "{}".into(),
        };
        let items = vec![user(Some("s1")), call("1"), result("1", 5), call("2")];
        // The turn runs on past the cut: its snapshot goes into the summary.
        assert_eq!(turn_checkpoint(&items, 2), Some("s1".into()));
        // A later user message ends that turn before the kept part.
        let mut with_next = items.clone();
        with_next.push(user(Some("s2")));
        assert_eq!(turn_checkpoint(&with_next, 2), None);
        // A second cut in the same turn finds the snapshot in the first cut's summary.
        let summary = Item::Summary {
            text: "notes".into(),
            request: Some("go".into()),
            read_files: Vec::new(),
            changed_files: vec!["a.rs".into()],
            turn_checkpoint: Some("s1".into()),
        };
        let after_cut = vec![summary, call("3"), result("3", 5)];
        assert_eq!(turn_checkpoint(&after_cut, 1), Some("s1".into()));

        // Once the turn has ended, what it changed is listed from that snapshot.
        let turns = HashMap::from([("s1".to_string(), vec!["gen.rs".to_string()])]);
        let (_, changed) = files_touched(&after_cut, &turns, Path::new("/p"));
        assert_eq!(changed, ["a.rs", "gen.rs"]);
    }

    #[test]
    fn the_request_updates_earlier_notes_and_adds_the_focus() {
        let first = summary_request(None, "T", None);
        assert!(
            first.contains("<transcript>\nT\n</transcript>") && first.contains("## Next steps")
        );
        assert!(!first.contains("earlier-notes") && !first.contains("concentrate"));

        let update = summary_request(Some("old"), "T", Some(" the parser "));
        assert!(
            update.starts_with("<earlier-notes>\nold\n</earlier-notes>"),
            "{update}"
        );
        assert!(
            update.contains("covers both") && update.ends_with("concentrate on this: the parser")
        );
        assert!(!summary_request(None, "T", Some("  ")).contains("concentrate"));

        assert_eq!(previous_summary(&[Item::summary("s")]), Some("s"));
        assert_eq!(previous_summary(&[user("u")]), None);
    }
}
