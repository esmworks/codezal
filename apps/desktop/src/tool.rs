//! What the timeline needs to draw one of codezal's tool calls.
//!
//! An ACP tool call carries no tool name, only a title, a kind and the raw arguments. The timeline picks how to
//! draw a call by its name and reads its arguments under its own keys, so the name is told from the kind and the
//! shape of the arguments, and the arguments are copied under the keys the timeline reads.

use codezal_protocol::ToolKind;
use serde_json::{Value, json};

/// The name the timeline draws a call by, and its input under the timeline's keys.
pub fn shape(kind: Option<ToolKind>, title: &str, raw: &Value) -> (String, Value) {
    let s = |k: &str| raw.get(k).and_then(Value::as_str).map(str::to_owned);
    let path = s("path");
    match kind {
        Some(ToolKind::Execute) if s("command").is_some() => (
            "bash".into(),
            json!({ "command": s("command"), "description": s("description").unwrap_or_default() }),
        ),
        Some(ToolKind::Read) if path.is_some() => {
            let mut input = json!({ "filePath": path });
            for k in ["offset", "limit"] {
                if let Some(v) = raw.get(k)
                    && let Some(o) = input.as_object_mut()
                {
                    o.insert(k.to_owned(), v.clone());
                }
            }
            ("read".into(), input)
        }
        Some(ToolKind::Edit) if path.is_some() && raw.get("content").is_some() => (
            "write".into(),
            json!({ "filePath": path, "content": s("content").unwrap_or_default() }),
        ),
        Some(ToolKind::Edit) if path.is_some() => {
            let (old, new) = edits(raw);
            (
                "edit".into(),
                json!({ "filePath": path, "oldString": old, "newString": new }),
            )
        }
        Some(ToolKind::Search) if s("pattern").is_some() => {
            let name = if title.starts_with("Find") {
                "glob"
            } else {
                "grep"
            };
            (
                name.into(),
                json!({ "pattern": s("pattern"), "path": path, "include": s("glob") }),
            )
        }
        Some(ToolKind::Search) if title.starts_with("List") => {
            ("list".into(), json!({ "path": path }))
        }
        Some(ToolKind::Fetch) if s("url").is_some() => {
            ("webfetch".into(), json!({ "url": s("url") }))
        }
        // Anything else is drawn as a plain call under its own title.
        _ => (
            title
                .split_whitespace()
                .next()
                .unwrap_or("tool")
                .to_lowercase(),
            raw.clone(),
        ),
    }
}

/// An edit's replacements as one before and one after, a blank line between them, for a call that has not yet
/// sent the file's diff.
fn edits(raw: &Value) -> (String, String) {
    let list = raw
        .get("edits")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let side = |k: &str| {
        list.iter()
            .filter_map(|e| e.get(k).and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    (side("oldText"), side("newText"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_drawn_as_a_shell_call() {
        let (name, input) = shape(
            Some(ToolKind::Execute),
            "ls -la",
            &json!({"command": "ls -la"}),
        );
        assert_eq!(name, "bash");
        assert_eq!(input["command"], "ls -la");
    }

    #[test]
    fn an_edit_takes_the_keys_the_diff_view_reads() {
        let raw = json!({"path": "src/a.rs", "edits": [{"oldText": "a", "newText": "b"}, {"oldText": "c", "newText": "d"}]});
        let (name, input) = shape(Some(ToolKind::Edit), "Edit src/a.rs", &raw);
        assert_eq!(name, "edit");
        assert_eq!(input["filePath"], "src/a.rs");
        assert_eq!(input["oldString"], "a\n\nc");
        assert_eq!(input["newString"], "b\n\nd");
    }

    #[test]
    fn a_whole_file_is_a_write() {
        let (name, input) = shape(
            Some(ToolKind::Edit),
            "Write a.txt",
            &json!({"path": "a.txt", "content": "hi"}),
        );
        assert_eq!((name.as_str(), &input["content"]), ("write", &json!("hi")));
    }

    #[test]
    fn searches_are_told_apart_by_their_title() {
        let raw = json!({"pattern": "*.rs"});
        assert_eq!(shape(Some(ToolKind::Search), "Find *.rs", &raw).0, "glob");
        assert_eq!(shape(Some(ToolKind::Search), "Grep *.rs", &raw).0, "grep");
        assert_eq!(
            shape(Some(ToolKind::Search), "List src", &json!({"path": "src"})).0,
            "list"
        );
    }

    #[test]
    fn an_unknown_call_keeps_its_arguments() {
        let raw = json!({"steps": []});
        assert_eq!(
            shape(Some(ToolKind::Think), "Update plan", &raw),
            ("update".into(), raw)
        );
    }
}
