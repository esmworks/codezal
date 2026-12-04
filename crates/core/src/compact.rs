//! What compaction summarises and what it keeps.
//!
//! Compaction keeps the most recent part of the history as it is and replaces everything before it with a
//! summary. The cut is made by size, not at the last user message: a long run of tool calls after one request is
//! exactly what fills the context, and cutting at the request would keep all of it. Sizes are estimated from text
//! length, since no tokenizer is at hand; the estimate only has to be good enough to choose a cut.

use std::collections::HashSet;

use codezal_providers::{Item, Part};

/// Tokens counted for a picture; providers charge roughly this for a typical screenshot.
const IMAGE_TOKENS: usize = 1500;
/// Longest tool output given to the summariser. Outputs are most of a long history and the summary needs their
/// gist, not their full text.
const SUMMARY_RESULT_CHARS: usize = 2000;

fn text_tokens(s: &str) -> usize {
    s.len().div_ceil(4)
}

fn parts_tokens(parts: &[Part]) -> usize {
    parts
        .iter()
        .map(|p| match p {
            Part::Text { text } => text_tokens(text),
            Part::Image { .. } => IMAGE_TOKENS,
        })
        .sum()
}

/// A rough token count of one item.
pub fn estimate(item: &Item) -> usize {
    match item {
        Item::User { content } => parts_tokens(content),
        Item::Assistant { text } | Item::Summary { text } => text_tokens(text),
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
    for i in (0..items.len()).rev() {
        match &items[i] {
            Item::ToolResult { call_id, .. } => {
                waiting.insert(call_id);
            }
            Item::ToolCall { call_id, .. } => {
                waiting.remove(call_id.as_str());
            }
            _ => {}
        }
        ok[i] = waiting.is_empty();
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
        let t = estimate(&items[start - 1]);
        if kept + t > keep_tokens {
            break;
        }
        kept += t;
        start -= 1;
    }
    // Keep less rather than more: a cut that keeps too much may not fix an overflow.
    let ok = cut_points(items);
    (start..items.len())
        .find(|&i| ok[i])
        .or_else(|| (1..start).rev().find(|&i| ok[i]))
}

/// The summarised items as the summariser gets them: long tool outputs shortened, pictures left out, and the
/// oldest items dropped when even that is larger than `budget_tokens`. A summary from an earlier compaction is
/// always kept, since it stands for everything before it.
pub fn summary_input(items: &[Item], budget_tokens: usize) -> Vec<Item> {
    let mut out: Vec<Item> = items
        .iter()
        .filter(|i| !matches!(i, Item::Reasoning { .. }))
        .map(|item| match item {
            Item::ToolResult {
                call_id,
                output,
                is_error,
                images,
            } => Item::ToolResult {
                call_id: call_id.clone(),
                output: shorten(output, !images.is_empty()),
                is_error: *is_error,
                images: Vec::new(),
            },
            // A whole file written or a long edit is as large as a long output.
            Item::ToolCall {
                call_id,
                name,
                arguments,
            } if arguments.len() > SUMMARY_RESULT_CHARS => Item::ToolCall {
                call_id: call_id.clone(),
                name: name.clone(),
                arguments: serde_json::json!({
                    "shortenedForTheSummary": arguments.chars().take(SUMMARY_RESULT_CHARS).collect::<String>()
                })
                .to_string(),
            },
            Item::User { content } => Item::User {
                content: content
                    .iter()
                    .map(|p| match p {
                        Part::Image { .. } => Part::Text {
                            text: "[picture]".into(),
                        },
                        other => other.clone(),
                    })
                    .collect(),
            },
            other => other.clone(),
        })
        .collect();
    let mut total: usize = out.iter().map(estimate).sum();
    if total <= budget_tokens {
        return out;
    }
    let first = usize::from(matches!(out.first(), Some(Item::Summary { .. })));
    let mut cut = first;
    while cut < out.len() && total > budget_tokens {
        total -= estimate(&out[cut]);
        cut += 1;
    }
    let ok = cut_points(&out);
    while cut < out.len() && !ok[cut] {
        cut += 1;
    }
    out.drain(first..cut);
    out
}

fn shorten(output: &str, had_images: bool) -> String {
    let mut s = match output.char_indices().nth(SUMMARY_RESULT_CHARS) {
        Some((i, _)) => format!(
            "{}\n[… {} more characters not shown]",
            &output[..i],
            output.len() - i
        ),
        None => output.to_string(),
    };
    if had_images {
        s.push_str("\n[picture]");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn summary_input_shortens_outputs_and_drops_the_oldest_when_too_big() {
        let items = vec![
            Item::Summary {
                text: "before".into(),
            },
            user("first"),
            call("a"),
            result("a", 100_000),
            user("second"),
        ];
        let out = summary_input(&items, 1_000_000);
        let Item::ToolResult { output, .. } = &out[3] else {
            panic!()
        };
        assert!(output.len() < 2200 && output.contains("more characters not shown"));

        let long_call = vec![Item::ToolCall {
            call_id: "w".into(),
            name: "write".into(),
            arguments: format!("{{\"content\":\"{}\"}}", "y".repeat(50_000)),
        }];
        let Item::ToolCall { arguments, .. } = &summary_input(&long_call, 1_000_000)[0] else {
            panic!()
        };
        assert!(arguments.len() < 2200, "{}", arguments.len());
        assert!(serde_json::from_str::<serde_json::Value>(arguments).is_ok());

        let out = summary_input(&items, 10);
        assert!(matches!(out[0], Item::Summary { .. }), "{out:?}");
        assert!(
            !out.iter().any(|i| matches!(i, Item::ToolResult { .. })),
            "{out:?}"
        );
    }
}
