//! The conversation as Codezal keeps it: one provider-independent list of items. Each client translates it to
//! its own wire format, so switching provider mid-session keeps the whole history usable.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text { text: String },
    Image { mime_type: String, data: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    User {
        content: Vec<Part>,
    },
    Assistant {
        text: String,
    },
    ToolCall {
        call_id: String,
        name: String,
        /// Arguments exactly as the model produced them (a JSON object in text form).
        arguments: String,
    },
    ToolResult {
        call_id: String,
        output: String,
        #[serde(default)]
        is_error: bool,
        /// Images the tool returned (a picture it read), given to the model with the text.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Part>,
    },
    /// Stands in for older items after compaction.
    Summary {
        text: String,
    },
    /// A block of the model's reasoning, kept to be sent back unchanged: Anthropic models continue their line of
    /// thought from it across tool calls, and check it against its signature. Other APIs leave it out.
    Reasoning {
        /// What the provider showed of the reasoning; often empty, or only a summary.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
        /// The opaque content of a redacted block.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redacted: Option<String>,
    },
}

impl Item {
    pub fn user_text(text: impl Into<String>) -> Item {
        Item::User {
            content: vec![Part::Text { text: text.into() }],
        }
    }
}

/// Result text written for a tool call that never got a result, for example because Codezal stopped while
/// it ran. Providers reject a history with an unanswered call.
pub const INTERRUPTED_RESULT: &str =
    "The tool call was interrupted before it finished; its result is unknown.";

/// Gives every tool call that has no result one, placed right after the run of calls and results it belongs
/// to: providers reject a history where a call is followed by anything but results. Returns the ids that got
/// one.
pub fn close_dangling_calls(items: &mut Vec<Item>) -> Vec<String> {
    let answered: std::collections::HashSet<String> = items
        .iter()
        .filter_map(|i| match i {
            Item::ToolResult { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    let mut closed = Vec::new();
    let mut out = Vec::with_capacity(items.len());
    let mut pending: Vec<String> = Vec::new();
    let flush = |out: &mut Vec<Item>, pending: &mut Vec<String>| {
        for id in pending.drain(..) {
            out.push(Item::ToolResult {
                call_id: id,
                output: INTERRUPTED_RESULT.into(),
                is_error: true,
                images: vec![],
            });
        }
    };
    for item in items.drain(..) {
        let in_tool_run = matches!(item, Item::ToolCall { .. } | Item::ToolResult { .. });
        if !in_tool_run {
            flush(&mut out, &mut pending);
        }
        if let Item::ToolCall { call_id, .. } = &item {
            if !answered.contains(call_id) {
                pending.push(call_id.clone());
                closed.push(call_id.clone());
            }
        }
        out.push(item);
    }
    flush(&mut out, &mut pending);
    *items = out;
    closed
}

/// Plain text of a user item, images left out.
pub fn parts_text(parts: &[Part]) -> String {
    parts
        .iter()
        .filter_map(|p| match p {
            Part::Text { text } => Some(text.as_str()),
            Part::Image { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_only_unanswered_calls() {
        let mut items = vec![
            Item::user_text("hi"),
            Item::ToolCall {
                call_id: "a".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            },
            Item::ToolResult {
                call_id: "a".into(),
                output: "ok".into(),
                is_error: false,
                images: vec![],
            },
            Item::ToolCall {
                call_id: "b".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            },
        ];
        assert_eq!(close_dangling_calls(&mut items), vec!["b".to_string()]);
        assert!(
            matches!(items.last(), Some(Item::ToolResult { call_id, is_error: true, .. }) if call_id == "b")
        );
        assert!(close_dangling_calls(&mut items).is_empty());
    }

    #[test]
    fn puts_the_result_before_a_later_user_item() {
        let mut items = vec![
            Item::ToolCall {
                call_id: "a".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            },
            Item::user_text("next"),
        ];
        close_dangling_calls(&mut items);
        assert!(matches!(&items[1], Item::ToolResult { call_id, .. } if call_id == "a"));
        assert!(matches!(&items[2], Item::User { .. }));
    }
}
