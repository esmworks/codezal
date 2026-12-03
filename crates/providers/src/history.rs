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
    },
    /// Stands in for older items after compaction.
    Summary {
        text: String,
    },
}

impl Item {
    pub fn user_text(text: impl Into<String>) -> Item {
        Item::User { content: vec![Part::Text { text: text.into() }] }
    }
}

/// Result text written for a tool call that never got a result, for example because Codezal stopped while
/// it ran. Providers reject a history with an unanswered call.
pub const INTERRUPTED_RESULT: &str = "The tool call was interrupted before it finished; its result is unknown.";

/// Appends a result for every tool call that has none and returns the ids that got one.
pub fn close_dangling_calls(items: &mut Vec<Item>) -> Vec<String> {
    let answered: std::collections::HashSet<String> = items
        .iter()
        .filter_map(|i| match i {
            Item::ToolResult { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    let dangling: Vec<String> = items
        .iter()
        .filter_map(|i| match i {
            Item::ToolCall { call_id, .. } if !answered.contains(call_id) => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    for id in &dangling {
        items.push(Item::ToolResult { call_id: id.clone(), output: INTERRUPTED_RESULT.into(), is_error: true });
    }
    dangling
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
            Item::ToolCall { call_id: "a".into(), name: "shell".into(), arguments: "{}".into() },
            Item::ToolResult { call_id: "a".into(), output: "ok".into(), is_error: false },
            Item::ToolCall { call_id: "b".into(), name: "shell".into(), arguments: "{}".into() },
        ];
        assert_eq!(close_dangling_calls(&mut items), vec!["b".to_string()]);
        assert!(matches!(items.last(), Some(Item::ToolResult { call_id, is_error: true, .. }) if call_id == "b"));
        assert!(close_dangling_calls(&mut items).is_empty());
    }
}
