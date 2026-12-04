//! Conversions between ACP content and Codezal's history.

use codezal_protocol::{
    ContentBlock, SessionUpdate, ToolCall, ToolCallContent, ToolCallStatus, ToolCallUpdate,
};
use codezal_providers::{Item, Part};
use codezal_tools::{parse_args, Registry};

/// Prompt blocks as history parts. Resources are inlined as text, since every provider takes text.
pub fn blocks_to_parts(blocks: &[ContentBlock]) -> Vec<Part> {
    let mut out = Vec::new();
    for b in blocks {
        match b {
            ContentBlock::Text { text } => out.push(Part::Text { text: text.clone() }),
            ContentBlock::Image {
                data, mime_type, ..
            } => out.push(Part::Image {
                mime_type: mime_type.clone(),
                data: data.clone(),
            }),
            ContentBlock::ResourceLink { uri, name, .. } => out.push(Part::Text {
                text: format!("[Attached resource {name}: {uri}]"),
            }),
            ContentBlock::Resource { resource } => match &resource.text {
                Some(t) => out.push(Part::Text {
                    text: format!("<resource uri=\"{}\">\n{t}\n</resource>", resource.uri),
                }),
                None => out.push(Part::Text {
                    text: format!("[Attached binary resource: {}]", resource.uri),
                }),
            },
            ContentBlock::Unsupported => {}
        }
    }
    out
}

pub fn part_to_block(p: &Part) -> ContentBlock {
    match p {
        Part::Text { text } => ContentBlock::text(text.clone()),
        Part::Image { mime_type, data } => ContentBlock::Image {
            data: data.clone(),
            mime_type: mime_type.clone(),
            uri: None,
        },
    }
}

/// Upper bound on tool output copied into client updates.
pub const MAX_CLIENT_TEXT: usize = 64 * 1024;

pub fn clip(text: &str) -> String {
    if text.len() <= MAX_CLIENT_TEXT {
        return text.to_string();
    }
    let mut end = MAX_CLIENT_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[…]", &text[..end])
}

/// The updates that show a stored history to a client (`session/load`).
pub fn replay(items: &[Item], registry: &Registry) -> Vec<SessionUpdate> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::User { content } => {
                for p in content {
                    out.push(SessionUpdate::UserMessageChunk {
                        content: part_to_block(p),
                        message_id: None,
                    });
                }
            }
            Item::Assistant { text } if !text.is_empty() => {
                out.push(SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::text(text.clone()),
                    message_id: None,
                })
            }
            Item::Assistant { .. } => {}
            Item::Reasoning { text, .. } if !text.is_empty() => {
                out.push(SessionUpdate::AgentThoughtChunk {
                    content: ContentBlock::text(text.clone()),
                    message_id: None,
                })
            }
            Item::Reasoning { .. } => {}
            Item::Summary { text } => out.push(SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text(format!(
                    "[Summary of the earlier conversation]\n{text}"
                )),
                message_id: None,
            }),
            Item::ToolCall {
                call_id,
                name,
                arguments,
            } => {
                let args = parse_args(arguments).unwrap_or_default();
                let tool = registry.get(name);
                out.push(SessionUpdate::ToolCall(ToolCall {
                    tool_call_id: call_id.clone(),
                    title: tool
                        .as_ref()
                        .map(|t| t.title(&args))
                        .unwrap_or_else(|| name.clone()),
                    kind: tool.as_ref().map(|t| t.kind()),
                    status: Some(ToolCallStatus::Pending),
                    content: vec![],
                    locations: vec![],
                    raw_input: Some(args),
                    raw_output: None,
                    meta: None,
                }));
            }
            Item::ToolResult {
                call_id,
                output,
                is_error,
                ..
            } => out.push(SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                tool_call_id: call_id.clone(),
                status: Some(if *is_error {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Completed
                }),
                content: Some(vec![ToolCallContent::Content {
                    content: ContentBlock::text(clip(output)),
                }]),
                ..Default::default()
            })),
        }
    }
    out
}

/// First line of the first text, shortened; used as the session title.
pub fn title_from(parts: &[Part]) -> Option<String> {
    let text = parts.iter().find_map(|p| match p {
        Part::Text { text } if !text.trim().is_empty() => Some(text.trim()),
        _ => None,
    })?;
    // A skill run with /skill:<name> is titled by the command, not by the skill text put in its place.
    let skill_title = text.strip_prefix("<skill name=\"").and_then(|rest| {
        let name = &rest[..rest.find('"')?];
        let request = text
            .rsplit_once("</skill>")
            .map(|(_, r)| r.trim())
            .unwrap_or("");
        Some(format!("/skill:{name} {request}").trim_end().to_string())
    });
    let line = skill_title
        .as_deref()
        .unwrap_or_else(|| text.lines().next().unwrap_or(text));
    let mut t: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        t.push('…');
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_run_is_titled_by_its_command() {
        let parts = [Part::Text {
            text: "<skill name=\"deploy\" location=\"/s/SKILL.md\">\nbody\n</skill>\n\nto staging"
                .into(),
        }];
        assert_eq!(title_from(&parts).unwrap(), "/skill:deploy to staging");
    }

    #[test]
    fn replays_a_tool_round_trip() {
        let items = vec![
            Item::user_text("run"),
            Item::Assistant { text: "ok".into() },
            Item::ToolCall {
                call_id: "c".into(),
                name: "bash".into(),
                arguments: "{\"command\":\"ls\"}".into(),
            },
            Item::ToolResult {
                call_id: "c".into(),
                output: "a".into(),
                is_error: false,
                images: vec![],
            },
        ];
        let u = replay(&items, &Registry::builtin());
        assert_eq!(u.len(), 4);
        assert!(
            matches!(&u[2], SessionUpdate::ToolCall(t) if t.title == "ls" && t.status == Some(ToolCallStatus::Pending))
        );
        assert!(
            matches!(&u[3], SessionUpdate::ToolCallUpdate(t) if t.status == Some(ToolCallStatus::Completed))
        );
    }

    #[test]
    fn title_is_first_line() {
        assert_eq!(
            title_from(&[Part::Text {
                text: "  fix the bug\nmore".into()
            }])
            .as_deref(),
            Some("fix the bug")
        );
    }
}
