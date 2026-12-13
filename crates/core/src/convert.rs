//! Conversions between ACP content and Codezal's history.

use codezal_protocol::{
    ContentBlock, SessionUpdate, ToolCall, ToolCallContent, ToolCallStatus, ToolCallUpdate,
};
use codezal_providers::{Item, Part};
use codezal_tools::{command, parse_args, Approval, Registry, Tool};
use serde_json::{json, Value};

/// The mark on a shell command that only looks around (`sed -n`, `grep`, `ls`, after a `cd`), so a client can
/// show it with the reads. One run in the background is left unmarked: what it returns is its id.
pub(crate) fn looking_meta(tool: Option<&dyn Tool>, args: &Value) -> Option<Value> {
    let background = args.get("run_in_background").and_then(Value::as_bool) == Some(true);
    match tool?.approval(args) {
        Approval::Commands(c) if !background && command::only_looks(&c) => {
            Some(json!({ "codezal": { "looksOnly": true } }))
        }
        _ => None,
    }
}

use codezal_providers::documents::PDF_MIME;

/// The last part of a resource's address, which OpenAI's APIs are given as the file's name.
fn file_name(uri: &str) -> String {
    uri.rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or("document.pdf")
        .to_string()
}

/// Prompt blocks as history parts. Resources are inlined as text, since every provider takes text; a PDF goes as
/// the document it is.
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
            ContentBlock::Resource { resource } => match (&resource.text, &resource.blob) {
                (Some(t), _) => out.push(Part::Text {
                    text: format!("<resource uri=\"{}\">\n{t}\n</resource>", resource.uri),
                }),
                (None, Some(blob)) if resource.mime_type.as_deref() == Some(PDF_MIME) => {
                    out.push(Part::Document {
                        mime_type: PDF_MIME.into(),
                        data: blob.clone(),
                        name: file_name(&resource.uri),
                        // Counted once the PDF is checked ([`crate::pictures::prompt_parts`]).
                        pages: 0,
                    })
                }
                (None, _) => out.push(Part::Text {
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
        // Named, not sent back: the client shows a PDF by its name, and its bytes would make a stored session slow
        // to open.
        Part::Document {
            mime_type, name, ..
        } => ContentBlock::ResourceLink {
            uri: name.clone(),
            name: name.clone(),
            mime_type: Some(mime_type.clone()),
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

/// Most bytes of pictures from calls' results a stored history shows again when it is opened. Each picture is also
/// in the history the model is sent, but a chat that read many screenshots would be slow to open with all of them;
/// the latest are the ones worth seeing.
const MOST_REPLAYED_PICTURE_BYTES: usize = 32 * 1024 * 1024;

/// The pictures a call's result carries, for the client to show with the call. A PDF is left out: the result's
/// text names it, and its bytes would make a stored session slow to open.
pub fn result_pictures(images: &[Part]) -> impl Iterator<Item = ToolCallContent> + '_ {
    images
        .iter()
        .filter(|p| matches!(p, Part::Image { .. }))
        .map(|p| ToolCallContent::Content {
            content: part_to_block(p),
        })
}

/// The calls whose pictures a replay shows: the latest, up to [`MOST_REPLAYED_PICTURE_BYTES`].
fn replayed_pictures(items: &[Item]) -> std::collections::HashSet<&str> {
    let mut shown = std::collections::HashSet::new();
    let mut bytes = 0;
    for item in items.iter().rev() {
        let Item::ToolResult {
            call_id, images, ..
        } = item
        else {
            continue;
        };
        let size: usize = images
            .iter()
            .map(|p| match p {
                Part::Image { data, .. } => data.len(),
                _ => 0,
            })
            .sum();
        if size == 0 {
            continue;
        }
        if bytes + size > MOST_REPLAYED_PICTURE_BYTES {
            break;
        }
        bytes += size;
        shown.insert(call_id.as_str());
    }
    shown
}

/// The updates that show a stored history to a client (`session/load`).
pub fn replay(items: &[Item], registry: &Registry) -> Vec<SessionUpdate> {
    let mut out = Vec::new();
    let pictured = replayed_pictures(items);
    // Calls of the `subagent` tool, whose results name their session.
    let mut subagents = std::collections::HashSet::new();
    for item in items {
        match item {
            Item::User { content, .. } => {
                for p in content {
                    let news =
                        matches!(p, Part::Text { text } if crate::session::wake::is_news(text));
                    out.push(SessionUpdate::UserMessageChunk {
                        content: part_to_block(p),
                        message_id: None,
                        meta: news.then(crate::session::wake::news_meta),
                    });
                }
            }
            Item::Assistant { text } if !text.is_empty() => {
                out.push(SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::text(text.clone()),
                    message_id: None,
                    meta: None,
                })
            }
            Item::Assistant { .. } => {}
            Item::Reasoning { text, .. } if !text.is_empty() => {
                out.push(SessionUpdate::AgentThoughtChunk {
                    content: ContentBlock::text(text.clone()),
                    message_id: None,
                    meta: None,
                })
            }
            Item::Reasoning { .. } => {}
            Item::Summary { .. } => out.push(SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text(item.summary_message().unwrap_or_default()),
                message_id: None,
                meta: None,
            }),
            Item::ToolCall {
                call_id,
                name,
                arguments,
            } => {
                let args = parse_args(arguments).unwrap_or_default();
                let tool = registry.get(name);
                let meta = crate::subagent::call_meta(name, None);
                if meta.is_some() {
                    subagents.insert(call_id.as_str());
                }
                let meta = meta.or_else(|| looking_meta(tool.as_deref(), &args));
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
                    meta,
                }));
            }
            Item::ToolResult {
                call_id,
                output,
                is_error,
                images,
            } => out.push(SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                tool_call_id: call_id.clone(),
                status: Some(if *is_error {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Completed
                }),
                content: Some(
                    std::iter::once(ToolCallContent::Content {
                        content: ContentBlock::text(clip(&codezal_tools::untrusted::unwrap(
                            output,
                        ))),
                    })
                    .chain(
                        pictured
                            .contains(call_id.as_str())
                            .then(|| result_pictures(images))
                            .into_iter()
                            .flatten(),
                    )
                    .collect(),
                ),
                // Read from the whole output: a long answer is clipped above, and its last line with it.
                meta: if subagents.contains(call_id.as_str()) {
                    crate::subagent::call_meta(
                        crate::subagent::NAME,
                        crate::subagent::session_in_output(output),
                    )
                } else {
                    None
                },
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
    fn a_replay_shows_the_latest_pictures_calls_read_and_no_pdf() {
        let read = |id: &str, images: Vec<Part>| Item::ToolResult {
            call_id: id.into(),
            output: "read".into(),
            is_error: false,
            images,
        };
        let picture = |bytes: usize| Part::Image {
            mime_type: "image/png".into(),
            data: "a".repeat(bytes),
        };
        let pdf = Part::Document {
            mime_type: PDF_MIME.into(),
            data: "b".into(),
            name: "a.pdf".into(),
            pages: 1,
        };
        let items = vec![
            read("old", vec![picture(MOST_REPLAYED_PICTURE_BYTES / 2 + 1)]),
            read("new", vec![picture(MOST_REPLAYED_PICTURE_BYTES / 2), pdf]),
        ];
        let pictures: Vec<usize> = replay(&items, &Registry::builtin())
            .iter()
            .map(|u| match u {
                SessionUpdate::ToolCallUpdate(t) => t
                    .content
                    .iter()
                    .flatten()
                    .filter(|c| {
                        matches!(
                            c,
                            ToolCallContent::Content {
                                content: ContentBlock::Image { .. }
                            }
                        )
                    })
                    .count(),
                _ => 0,
            })
            .collect();
        // The older picture would pass the limit with the newer one; the PDF is named by the text alone.
        assert_eq!(pictures, [0, 1]);
    }

    #[test]
    fn a_command_that_only_looks_is_marked_and_one_in_the_background_is_not() {
        let call = |id: &str, arguments: &str| Item::ToolCall {
            call_id: id.into(),
            name: "bash".into(),
            arguments: arguments.into(),
        };
        let items = vec![
            call("a", r#"{"command":"cd /w && sed -n 1,9p a.rs | head"}"#),
            call("b", r#"{"command":"ls","run_in_background":true}"#),
            call("c", r#"{"command":"cargo test"}"#),
        ];
        let marks: Vec<bool> = replay(&items, &Registry::builtin())
            .iter()
            .map(|u| match u {
                SessionUpdate::ToolCall(t) => t
                    .meta
                    .as_ref()
                    .is_some_and(|m| m["codezal"]["looksOnly"] == true),
                _ => panic!("{u:?}"),
            })
            .collect();
        assert_eq!(marks, [true, false, false]);
    }

    #[test]
    fn a_replayed_subagent_names_its_session_even_when_its_answer_is_clipped() {
        let answer = format!(
            "{}\n\nsession_id: kid-1 (pass it to continue this subagent)",
            "x".repeat(200 * 1024)
        );
        let items = vec![
            Item::ToolCall {
                call_id: "s".into(),
                name: crate::subagent::NAME.into(),
                arguments: "{\"prompt\":\"look\"}".into(),
            },
            Item::ToolResult {
                call_id: "s".into(),
                output: answer,
                is_error: false,
                images: vec![],
            },
            Item::ToolCall {
                call_id: "b".into(),
                name: "bash".into(),
                arguments: "{\"command\":\"make\"}".into(),
            },
        ];
        let u = replay(&items, &Registry::builtin());
        let SessionUpdate::ToolCall(call) = &u[0] else {
            panic!("{:?}", u[0]);
        };
        assert_eq!(call.meta.as_ref().unwrap()["codezal"]["subagent"], true);
        let SessionUpdate::ToolCallUpdate(done) = &u[1] else {
            panic!("{:?}", u[1]);
        };
        assert_eq!(
            done.meta.as_ref().unwrap()["codezal"]["subagentSessionId"],
            "kid-1"
        );
        // Other tools carry nothing.
        assert!(matches!(&u[2], SessionUpdate::ToolCall(t) if t.meta.is_none()));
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
