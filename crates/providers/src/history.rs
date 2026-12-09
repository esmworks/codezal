//! The conversation as Codezal keeps it: one provider-independent list of items. Each client translates it to
//! its own wire format, so switching provider mid-session keeps the whole history usable.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text {
        text: String,
    },
    Image {
        mime_type: String,
        data: String,
    },
    /// A document the model reads as it is, pages and all: a PDF. `name` is the file's name, which OpenAI's
    /// APIs require with the data.
    Document {
        mime_type: String,
        data: String,
        #[serde(default)]
        name: String,
    },
}

impl Part {
    /// The note a document is sent as to a model that takes none.
    pub fn document_note(name: &str) -> Part {
        Part::Text {
            text: format!(
                "[The PDF {name} is not shown: this model is not set up to read PDFs (pdfInput in the config).]"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    User {
        content: Vec<Part>,
        /// The snapshot of the working folder's files taken before this message, which going back to it puts
        /// back ([`crate`] users keep it opaque).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkpoint: Option<String>,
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
        /// Pictures and documents the tool returned (a picture or PDF it read), given to the model with the
        /// text. The name stays `images`, as stored sessions have it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Part>,
    },
    /// Stands in for older items after compaction.
    Summary {
        text: String,
        /// The user's request still being worked on when the history was cut inside its turn, word for word.
        /// Kept apart from the text so that it survives every later cut in the same turn unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        /// Files read over the whole session and not changed, oldest first. Kept apart from the text so that
        /// they are carried from one compaction to the next as they are, not as a summariser retells them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        read_files: Vec<String>,
        /// Files written or edited over the whole session, oldest first.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        changed_files: Vec<String>,
        /// The snapshot the turn still running at the cut began with, as its user message kept it (that
        /// message's `checkpoint`). The message is summarised away; once the turn ends, what it changed is found
        /// from this.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_checkpoint: Option<String>,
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
            checkpoint: None,
        }
    }

    /// A summary without file lists.
    pub fn summary(text: impl Into<String>) -> Item {
        Item::Summary {
            text: text.into(),
            request: None,
            read_files: Vec::new(),
            changed_files: Vec::new(),
            turn_checkpoint: None,
        }
    }

    /// The text a summary is given to the model as, with its file lists; `None` for other items.
    pub fn summary_message(&self) -> Option<String> {
        let Item::Summary {
            text,
            request,
            read_files,
            changed_files,
            ..
        } = self
        else {
            return None;
        };
        let mut out = format!("Summary of the earlier conversation:\n{text}");
        if let Some(r) = request {
            out.push_str("\n\nThe user's request being worked on, as they wrote it:\n");
            out.push_str(r);
        }
        for (title, files) in [
            ("Files changed in this session", changed_files),
            ("Files read in this session", read_files),
        ] {
            if !files.is_empty() {
                out.push_str(&format!("\n\n{title}:"));
                for f in files {
                    out.push_str("\n- ");
                    out.push_str(f);
                }
            }
        }
        Some(out)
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

/// Replaces every document in `items` with a note saying it is not shown, for a model that takes none. A PDF
/// read while another model was in use stays in the history, and sent as it is it would make every request
/// fail.
pub fn documents_as_notes(items: &mut [Item]) {
    let swap = |parts: &mut Vec<Part>| {
        for p in parts.iter_mut() {
            if let Part::Document { name, .. } = p {
                *p = Part::document_note(name);
            }
        }
    };
    for item in items {
        match item {
            Item::User { content, .. } => swap(content),
            Item::ToolResult { output, images, .. } => {
                for p in images.iter() {
                    if let Part::Document { name, .. } = p {
                        if let Part::Text { text } = Part::document_note(name) {
                            output.push('\n');
                            output.push_str(&text);
                        }
                    }
                }
                images.retain(|p| !matches!(p, Part::Document { .. }));
            }
            _ => {}
        }
    }
}

/// Plain text of a user item, pictures and documents left out.
pub fn parts_text(parts: &[Part]) -> String {
    parts
        .iter()
        .filter_map(|p| match p {
            Part::Text { text } => Some(text.as_str()),
            Part::Image { .. } | Part::Document { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(name: &str) -> Part {
        Part::Document {
            mime_type: "application/pdf".into(),
            data: "JVBERi0=".into(),
            name: name.into(),
        }
    }

    #[test]
    fn documents_become_notes_for_a_model_that_takes_none() {
        let mut items = vec![
            Item::User {
                content: vec![
                    Part::Text {
                        text: "read it".into(),
                    },
                    pdf("spec.pdf"),
                ],
                checkpoint: None,
            },
            Item::ToolResult {
                call_id: "c".into(),
                output: "Read PDF file a.pdf".into(),
                is_error: false,
                images: vec![pdf("a.pdf")],
            },
        ];
        documents_as_notes(&mut items);
        let Item::User { content, .. } = &items[0] else {
            panic!()
        };
        assert!(matches!(&content[1], Part::Text { text } if text.contains("spec.pdf")));
        let Item::ToolResult { output, images, .. } = &items[1] else {
            panic!()
        };
        assert!(images.is_empty() && output.contains("a.pdf is not shown"));
    }

    #[test]
    fn a_document_keeps_its_name_through_storage() {
        let back: Part =
            serde_json::from_str(&serde_json::to_string(&pdf("x.pdf")).unwrap()).unwrap();
        assert_eq!(back, pdf("x.pdf"));
    }

    #[test]
    fn a_summary_lists_its_files_and_reads_from_files_without_them() {
        let old: Item = serde_json::from_str(r#"{"type":"summary","text":"notes"}"#).unwrap();
        assert_eq!(old, Item::summary("notes"));
        assert_eq!(
            serde_json::to_string(&old).unwrap(),
            r#"{"type":"summary","text":"notes"}"#
        );
        assert_eq!(
            old.summary_message().unwrap(),
            "Summary of the earlier conversation:\nnotes"
        );

        let with_files = Item::Summary {
            text: "notes".into(),
            request: Some("fix it".into()),
            read_files: vec!["a.rs".into()],
            changed_files: vec!["b.rs".into(), "c.rs".into()],
            turn_checkpoint: None,
        };
        assert_eq!(
            with_files.summary_message().unwrap(),
            "Summary of the earlier conversation:\nnotes\n\nThe user's request being worked on, as they \
             wrote it:\nfix it\n\nFiles changed in this session:\n- b.rs\n- c.rs\
             \n\nFiles read in this session:\n- a.rs"
        );
        let back: Item =
            serde_json::from_str(&serde_json::to_string(&with_files).unwrap()).unwrap();
        assert_eq!(back, with_files);
        assert_eq!(Item::user_text("u").summary_message(), None);
    }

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
