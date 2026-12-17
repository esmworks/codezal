//! OpenAI Chat Completions (`POST {base}/chat/completions`, streamed).

use std::collections::BTreeMap;

use futures::StreamExt;
use serde_json::{json, Value};

use crate::history::{Item, Part};
use crate::{
    post_json, sse, EventStream, FinishReason, ModelEvent, ModelRequest, Provider, ProviderConfig,
    ProviderError,
};

pub struct ChatProvider {
    pub(crate) cfg: ProviderConfig,
    pub(crate) http: reqwest::Client,
}

/// A picture or document as a content part; `None` for text.
fn media_part(p: &Part) -> Option<Value> {
    match p {
        Part::Image { mime_type, data } => Some(
            json!({"type": "image_url", "image_url": {"url": crate::data_url(mime_type, data)}}),
        ),
        Part::Document {
            mime_type,
            data,
            name,
            ..
        } => Some(
            json!({"type": "file", "file": {"filename": name, "file_data": crate::data_url(mime_type, data)}}),
        ),
        Part::Text { .. } => None,
    }
}

fn user_content(parts: &[Part]) -> Value {
    if parts.iter().all(|p| matches!(p, Part::Text { .. })) {
        return Value::String(crate::history::parts_text(parts));
    }
    Value::Array(
        parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text } => Some(json!({"type": "text", "text": text})),
                _ => media_part(p),
            })
            .collect(),
    )
}

/// Builds the `messages` array. Assistant text and the tool calls after it become one assistant message.
pub fn messages(req: &ModelRequest) -> Vec<Value> {
    // An empty system message is skipped: some servers reject one, and it tells the model nothing.
    let mut out = Vec::new();
    if !req.system.is_empty() {
        out.push(json!({"role": "system", "content": req.system}));
    }
    let mut pending_assistant: Option<(String, Vec<Value>)> = None;
    let flush = |out: &mut Vec<Value>, pending: &mut Option<(String, Vec<Value>)>| {
        if let Some((text, calls)) = pending.take() {
            let mut m = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { Value::String(text) }});
            if !calls.is_empty() {
                crate::set_field(&mut m, "tool_calls", Value::Array(calls));
            }
            out.push(m);
        }
    };
    // Tool messages carry text only, so pictures and documents a tool returned follow the run of results in a
    // user message.
    let mut images: Vec<Value> = Vec::new();
    let flush_images = |out: &mut Vec<Value>, images: &mut Vec<Value>| {
        if !images.is_empty() {
            let mut content =
                vec![json!({"type": "text", "text": "Attached file(s) from tool result:"})];
            content.append(images);
            out.push(json!({"role": "user", "content": content}));
        }
    };
    for item in &req.items {
        if !matches!(item, Item::ToolResult { .. }) {
            flush_images(&mut out, &mut images);
        }
        match item {
            Item::Assistant { text } => {
                flush(&mut out, &mut pending_assistant);
                pending_assistant = Some((text.clone(), Vec::new()));
            }
            Item::ToolCall {
                call_id,
                name,
                arguments,
            } => {
                let entry = pending_assistant.get_or_insert_with(|| (String::new(), Vec::new()));
                entry.1.push(json!({"id": call_id, "type": "function", "function": {"name": name, "arguments": arguments}}));
            }
            Item::ToolResult {
                call_id,
                output,
                images: pictures,
                ..
            } => {
                flush(&mut out, &mut pending_assistant);
                out.push(json!({"role": "tool", "tool_call_id": call_id, "content": output}));
                images.extend(pictures.iter().filter_map(media_part));
            }
            Item::User { content, .. } => {
                flush(&mut out, &mut pending_assistant);
                out.push(json!({"role": "user", "content": user_content(content)}));
            }
            // Only Anthropic takes reasoning back; leaving it out keeps the assistant message whole.
            Item::Reasoning { .. } => {}
            Item::Summary { .. } => {
                flush(&mut out, &mut pending_assistant);
                out.push(json!({"role": "user", "content": item.summary_message()}));
            }
        }
    }
    flush(&mut out, &mut pending_assistant);
    flush_images(&mut out, &mut images);
    out
}

/// Claude models behind OpenRouter's Chat Completions endpoint cache only what is marked, as on Anthropic's own
/// API; other providers there cache on their own and some reject the extra field.
fn wants_cache_marks(req: &ModelRequest, base_url: &str) -> bool {
    base_url.contains("openrouter.ai") && req.model.starts_with("anthropic/")
}

/// Turns a message's text into one text part carrying `cache_control`, or marks the last part of an array.
/// Returns false when the message has no content to mark (an assistant message with only tool calls).
fn mark_message(m: &mut Value) -> bool {
    let mark = json!({"type": "ephemeral"});
    match &mut m["content"] {
        Value::String(text) if !text.is_empty() => {
            let text = std::mem::take(text);
            m["content"] = json!([{"type": "text", "text": text, "cache_control": mark}]);
            true
        }
        Value::Array(parts) => match parts.last_mut() {
            Some(p) => {
                p["cache_control"] = mark;
                true
            }
            None => false,
        },
        _ => false,
    }
}

/// Marks the system prompt (which the tools render before) and the end of the conversation, as the Anthropic
/// client does.
fn add_cache_marks(messages: &mut [Value]) {
    if let Some(system) = messages.first_mut().filter(|m| m["role"] == "system") {
        mark_message(system);
    }
    for m in messages.iter_mut().skip(1).rev() {
        if mark_message(m) {
            break;
        }
    }
}

pub fn body(req: &ModelRequest, base_url: &str) -> Value {
    let mut messages = messages(req);
    if wants_cache_marks(req, base_url) {
        add_cache_marks(&mut messages);
    }
    let mut b = json!({
        "model": req.model,
        "messages": messages,
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    // OpenAI deprecated `max_tokens` and its reasoning models refuse it; other servers that speak this format
    // may know only the old name.
    let limit = if crate::is_openai(base_url) {
        "max_completion_tokens"
    } else {
        "max_tokens"
    };
    crate::set_field(&mut b, limit, json!(req.max_tokens));
    if let Some(key) = crate::openai_cache_key(req, base_url) {
        crate::set_field(&mut b, "prompt_cache_key", json!(key));
    }
    if let Some(effort) = &req.effort {
        crate::set_field(
            &mut b,
            "reasoning_effort",
            json!(crate::openai_effort(effort)),
        );
    }
    if !req.tools.is_empty() {
        crate::set_field(
            &mut b,
            "tools",
            Value::Array(
                req.tools
                    .iter()
                    .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.parameters}}))
                    .collect(),
            ),
        );
    }
    b
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    args: String,
}

/// Folds streamed chunks into events. Tool calls are emitted whole when the stream reports its finish reason
/// or ends.
#[derive(Default)]
pub struct ChatDecoder {
    calls: BTreeMap<u64, PartialCall>,
    finish: Option<FinishReason>,
    done: bool,
}

impl ChatDecoder {
    pub fn feed(&mut self, data: &str) -> Result<Vec<ModelEvent>, ProviderError> {
        let mut out = Vec::new();
        if data.trim() == "[DONE]" {
            out.extend(self.finish());
            return Ok(out);
        }
        let v: Value = serde_json::from_str(data)
            .map_err(|e| ProviderError::Protocol(format!("{e}: {data}")))?;
        if let Some(err) = v.get("error") {
            return Err(ProviderError::Http {
                status: 500,
                message: crate::mask::mask(
                    err.get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("stream error"),
                    &[],
                ),
            });
        }
        if let Some(choice) = v.get("choices").and_then(|c| c.get(0)) {
            let delta = &choice["delta"];
            for key in ["reasoning_content", "reasoning"] {
                if let Some(t) = delta.get(key).and_then(Value::as_str) {
                    if !t.is_empty() {
                        out.push(ModelEvent::ReasoningDelta(t.into()));
                    }
                }
            }
            if let Some(t) = delta.get("content").and_then(Value::as_str) {
                if !t.is_empty() {
                    out.push(ModelEvent::TextDelta(t.into()));
                }
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for c in calls {
                    let index = c.get("index").and_then(Value::as_u64).unwrap_or(0);
                    let p = self.calls.entry(index).or_default();
                    if let Some(id) = c.get("id").and_then(Value::as_str) {
                        p.id = id.into();
                    }
                    if let Some(n) = c.pointer("/function/name").and_then(Value::as_str) {
                        p.name.push_str(n);
                    }
                    if let Some(a) = c.pointer("/function/arguments").and_then(Value::as_str) {
                        p.args.push_str(a);
                    }
                }
            }
            if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish = Some(match fr {
                    "tool_calls" | "function_call" => FinishReason::ToolCalls,
                    "length" => FinishReason::Length,
                    "content_filter" => FinishReason::Refusal,
                    _ => FinishReason::Stop,
                });
            }
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            let n = |p: &str| u.pointer(p).and_then(Value::as_u64).unwrap_or(0);
            out.push(ModelEvent::Usage {
                input_tokens: n("/prompt_tokens"),
                output_tokens: n("/completion_tokens"),
                cache_read_tokens: n("/prompt_tokens_details/cached_tokens"),
                cache_write_tokens: n("/prompt_tokens_details/cache_write_tokens"),
            });
        }
        Ok(out)
    }

    pub fn finish(&mut self) -> Vec<ModelEvent> {
        if self.done {
            return Vec::new();
        }
        self.done = true;
        let mut out = Vec::new();
        let calls = std::mem::take(&mut self.calls);
        let had_calls = !calls.is_empty();
        for (i, c) in calls {
            let call_id = if c.id.is_empty() {
                format!("call_{i}")
            } else {
                c.id
            };
            let arguments = if c.args.trim().is_empty() {
                "{}".to_string()
            } else {
                c.args
            };
            out.push(ModelEvent::ToolCall {
                call_id,
                name: c.name,
                arguments,
            });
        }
        let reason = match self.finish {
            Some(r) => r,
            None if had_calls => FinishReason::ToolCalls,
            None => FinishReason::Stop,
        };
        out.push(ModelEvent::Finished(if had_calls {
            FinishReason::ToolCalls
        } else {
            reason
        }));
        out
    }
}

#[async_trait::async_trait]
impl Provider for ChatProvider {
    fn takes_pdf(&self) -> bool {
        crate::is_openai(&self.cfg.base_url)
    }

    async fn stream(&self, req: &ModelRequest) -> Result<EventStream, ProviderError> {
        let url = crate::join(&self.cfg.base_url, "chat/completions");
        let resp = post_json(
            &self.http,
            &url,
            &self.cfg,
            req.cache_key.as_deref(),
            &body(req, &self.cfg.base_url),
        )
        .await?;
        let events = sse::events(Box::pin(resp.bytes_stream()));
        let stream = futures::stream::unfold(
            (
                Box::pin(events),
                ChatDecoder::default(),
                std::collections::VecDeque::new(),
            ),
            |(mut events, mut dec, mut queue)| async move {
                loop {
                    if let Some(ev) = queue.pop_front() {
                        return Some((Ok(ev), (events, dec, queue)));
                    }
                    if dec.done {
                        return None;
                    }
                    match events.next().await {
                        Some(Ok(ev)) => match dec.feed(&ev.data) {
                            Ok(evs) => queue.extend(evs),
                            Err(e) => {
                                dec.done = true;
                                return Some((Err(e), (events, dec, queue)));
                            }
                        },
                        Some(Err(e)) => {
                            dec.done = true;
                            return Some((
                                Err(ProviderError::Network(e.to_string())),
                                (events, dec, queue),
                            ));
                        }
                        None => queue.extend(dec.finish()),
                    }
                }
            },
        );
        Ok(Box::pin(stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolSpec;

    fn req(items: Vec<Item>) -> ModelRequest {
        ModelRequest {
            model: "m".into(),
            system: "sys".into(),
            items,
            tools: vec![],
            max_tokens: 100,
            cache_key: None,
            effort: None,
            cache_hour: false,
        }
    }

    #[test]
    fn caches_by_session_on_openai_and_marks_claude_on_openrouter() {
        let mut r = req(vec![
            Item::user_text("hi"),
            Item::ToolCall {
                call_id: "c".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            },
        ]);
        r.cache_key = Some("session-1".into());
        let b = body(&r, "https://api.openai.com/v1");
        assert_eq!(b["prompt_cache_key"], "session-1");
        assert_eq!(b["max_completion_tokens"], 100);
        assert!(b.get("max_tokens").is_none());
        let local = body(&r, "http://localhost:11434/v1");
        assert_eq!(local["max_tokens"], 100);
        assert!(local.get("max_completion_tokens").is_none());
        assert!(b["messages"][0].get("content").unwrap().is_string());
        assert!(body(&r, "http://localhost:11434/v1")
            .get("prompt_cache_key")
            .is_none());

        r.model = "anthropic/claude-sonnet".into();
        let b = body(&r, "https://openrouter.ai/api/v1");
        assert!(b.get("prompt_cache_key").is_none());
        assert_eq!(b["messages"][0]["content"][0]["text"], "sys");
        assert_eq!(
            b["messages"][0]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
        // The last message holds only a tool call, so the user message before it carries the mark.
        assert!(b["messages"][2]["content"].is_null());
        assert_eq!(
            b["messages"][1]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );

        r.model = "openai/gpt-5".into();
        let b = body(&r, "https://openrouter.ai/api/v1");
        assert!(b["messages"][0]["content"].is_string());
    }

    #[test]
    fn leaves_out_an_empty_system_message() {
        let mut r = req(vec![Item::user_text("hi")]);
        r.system.clear();
        let m = messages(&r);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0]["role"], "user");
    }

    #[test]
    fn groups_text_and_tool_calls_into_one_assistant_message() {
        let r = req(vec![
            Item::user_text("run it"),
            Item::Assistant {
                text: "Running.".into(),
            },
            Item::ToolCall {
                call_id: "c1".into(),
                name: "bash".into(),
                arguments: "{\"command\":\"ls\"}".into(),
            },
            Item::ToolResult {
                call_id: "c1".into(),
                output: "a\n".into(),
                is_error: false,
                images: vec![],
            },
        ]);
        let m = messages(&r);
        assert_eq!(m.len(), 4);
        assert_eq!(m[2]["role"], "assistant");
        assert_eq!(m[2]["content"], "Running.");
        assert_eq!(m[2]["tool_calls"][0]["function"]["name"], "bash");
        assert_eq!(m[3]["role"], "tool");
    }

    #[test]
    fn pictures_from_tools_follow_the_results_in_a_user_message() {
        let result = |id: &str, images| Item::ToolResult {
            call_id: id.into(),
            output: "out".into(),
            is_error: false,
            images,
        };
        let call = |id: &str| Item::ToolCall {
            call_id: id.into(),
            name: "read".into(),
            arguments: "{}".into(),
        };
        let r = req(vec![
            Item::user_text("look"),
            call("a"),
            call("b"),
            result(
                "a",
                vec![Part::Image {
                    mime_type: "image/png".into(),
                    data: "iVBO".into(),
                }],
            ),
            result("b", vec![]),
            Item::Assistant { text: "ok".into() },
        ]);
        let m = messages(&r);
        let roles: Vec<&str> = m.iter().map(|x| x["role"].as_str().unwrap()).collect();
        assert_eq!(
            roles,
            [
                "system",
                "user",
                "assistant",
                "tool",
                "tool",
                "user",
                "assistant"
            ]
        );
        assert_eq!(m[5]["content"][1]["type"], "image_url");
        assert_eq!(
            m[5]["content"][1]["image_url"]["url"],
            "data:image/png;base64,iVBO"
        );
    }

    #[test]
    fn pdfs_go_as_file_parts_in_messages_and_after_tool_results() {
        let pdf = || Part::Document {
            mime_type: "application/pdf".into(),
            data: "JVBE".into(),
            name: "spec.pdf".into(),
            pages: 1,
        };
        let r = req(vec![
            Item::User {
                content: vec![
                    Part::Text {
                        text: "read".into(),
                    },
                    pdf(),
                ],
                checkpoint: None,
            },
            Item::ToolCall {
                call_id: "t1".into(),
                name: "read".into(),
                arguments: "{}".into(),
            },
            Item::ToolResult {
                call_id: "t1".into(),
                output: "Read PDF file spec.pdf".into(),
                is_error: false,
                images: vec![pdf()],
            },
        ]);
        let m = messages(&r);
        let file = &m[1]["content"][1];
        assert_eq!(file["type"], "file");
        assert_eq!(file["file"]["filename"], "spec.pdf");
        assert_eq!(
            file["file"]["file_data"],
            "data:application/pdf;base64,JVBE"
        );
        assert_eq!(m[4]["role"], "user");
        assert_eq!(m[4]["content"][1]["type"], "file");
    }

    #[test]
    fn tool_definitions_use_function_shape() {
        let mut r = req(vec![Item::user_text("x")]);
        r.tools.push(ToolSpec {
            name: "bash".into(),
            description: "d".into(),
            parameters: json!({"type":"object"}),
        });
        assert_eq!(body(&r, "http://x")["tools"][0]["function"]["name"], "bash");
    }

    #[test]
    fn decodes_streamed_tool_call() {
        let mut d = ChatDecoder::default();
        let mut evs = vec![];
        for line in [
            r#"{"choices":[{"index":0,"delta":{"role":"assistant","content":"Running it."},"finish_reason":null}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"bash","arguments":""}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"command\":"}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":3,"prompt_tokens_details":{"cached_tokens":8}}}"#,
            "[DONE]",
        ] {
            evs.extend(d.feed(line).unwrap());
        }
        assert_eq!(evs[0], ModelEvent::TextDelta("Running it.".into()));
        assert!(evs.contains(&ModelEvent::ToolCall {
            call_id: "call_1".into(),
            name: "bash".into(),
            arguments: "{\"command\":\"ls\"}".into()
        }));
        assert!(evs.contains(&ModelEvent::Usage {
            input_tokens: 10,
            output_tokens: 3,
            cache_read_tokens: 8,
            cache_write_tokens: 0,
        }));
        assert_eq!(
            evs.last(),
            Some(&ModelEvent::Finished(FinishReason::ToolCalls))
        );
    }
}
