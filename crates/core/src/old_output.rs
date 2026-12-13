//! The cheap way to free context: the output of older tool calls is put aside, each replaced by a line naming the
//! call, before the history is summarised. Every result is sent again with every request, and in a long session
//! file reads and command output fill most of the window; clearing the older ones often frees enough that no
//! summary, with its model call and what it loses, is needed.
//!
//! It runs only when a compaction is due, so the history's beginning, which providers cache, changes as seldom as a
//! summary would change it. The latest results are what the model is working on and stay, as do errors, which it
//! learns from, and results with pictures or documents, which are counted apart. The model can run a cleared call
//! again; the placeholder says so.

use codezal_providers::Item;

/// How many of the latest tool results stay whole.
const KEEP_RECENT: usize = 5;
/// Results shorter than this, in estimated tokens, stay: their placeholder would free next to nothing.
const MIN_TOKENS: usize = 100;

/// The placeholder put in place of a cleared result of the tool `name`.
fn placeholder(name: &str) -> String {
    format!(
        "[The output of this `{name}` call was cleared to free context. Run the call again if you need it.]"
    )
}

/// The history with the output of older tool calls cleared, or `None` when none can be.
pub fn clear(items: &[Item]) -> Option<Vec<Item>> {
    let results: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| matches!(it, Item::ToolResult { .. }))
        .map(|(i, _)| i)
        .collect();
    let older = results.len().saturating_sub(KEEP_RECENT);
    let mut out = items.to_vec();
    let mut cleared = false;
    for &i in results.iter().take(older) {
        let Some(Item::ToolResult {
            call_id,
            output,
            is_error: false,
            images,
        }) = out.get_mut(i)
        else {
            continue;
        };
        if !images.is_empty() || crate::compact::text_tokens(output) < MIN_TOKENS {
            continue;
        }
        let name = items
            .iter()
            .find_map(|it| match it {
                Item::ToolCall {
                    call_id: id, name, ..
                } if id == call_id => Some(name.as_str()),
                _ => None,
            })
            .unwrap_or("tool");
        *output = placeholder(name);
        cleared = true;
    }
    cleared.then_some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str) -> Item {
        Item::ToolCall {
            call_id: id.into(),
            name: name.into(),
            arguments: "{}".into(),
        }
    }

    fn result(id: &str, output: &str, is_error: bool) -> Item {
        Item::ToolResult {
            call_id: id.into(),
            output: output.into(),
            is_error,
            images: Vec::new(),
        }
    }

    #[test]
    fn older_long_results_are_cleared_and_the_latest_errors_and_short_ones_stay() {
        let long = "x".repeat(4000);
        let mut items = vec![Item::user_text("go")];
        items.push(call("a", "read"));
        items.push(result("a", &long, false));
        items.push(call("b", "bash"));
        items.push(result("b", &long, true));
        items.push(call("c", "bash"));
        items.push(result("c", "short", false));
        for n in 0..KEEP_RECENT {
            let id = format!("r{n}");
            items.push(call(&id, "read"));
            items.push(result(&id, &long, false));
        }
        let out = clear(&items).unwrap();
        let Item::ToolResult { output, .. } = &out[2] else {
            panic!()
        };
        assert!(output.contains("`read` call was cleared"), "{output}");
        assert_eq!(out[4], items[4]);
        assert_eq!(out[6], items[6]);
        assert_eq!(out[7..], items[7..]);
        // What is cleared once is short: nothing more to clear.
        assert!(clear(&out).is_none());
    }
}
