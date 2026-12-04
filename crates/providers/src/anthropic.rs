//! Anthropic Messages (`POST {base}/v1/messages`, streamed).

use std::collections::BTreeMap;

use futures::StreamExt;
use serde_json::{json, Value};

use crate::history::{Item, Part};
use crate::{
    post_json, sse, EventStream, FinishReason, ModelEvent, ModelRequest, Provider, ProviderConfig,
    ProviderError,
};

pub const API_VERSION: &str = "2023-06-01";

pub struct AnthropicProvider {
    pub(crate) cfg: ProviderConfig,
    pub(crate) http: reqwest::Client,
}

/// Messages must alternate user and assistant, so consecutive items of one side are merged into one message;
/// tool results travel in a user message.
pub fn messages(req: &ModelRequest) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut push = |role: &str, block: Value| {
        if let Some(last) = out.last_mut() {
            if last["role"] == role {
                last["content"]
                    .as_array_mut()
                    .expect("content array")
                    .push(block);
                return;
            }
        }
        out.push(json!({"role": role, "content": [block]}));
    };
    for item in &req.items {
        match item {
            Item::User { content } => {
                for p in content {
                    match p {
                        Part::Text { text } => push("user", json!({"type": "text", "text": text})),
                        Part::Image { mime_type, data } => push(
                            "user",
                            json!({"type": "image", "source": {"type": "base64", "media_type": mime_type, "data": data}}),
                        ),
                    }
                }
            }
            Item::Summary { text } => push(
                "user",
                json!({"type": "text", "text": format!("Summary of the earlier conversation:\n{text}")}),
            ),
            Item::Assistant { text } if text.is_empty() => {}
            Item::Assistant { text } => push("assistant", json!({"type": "text", "text": text})),
            Item::ToolCall {
                call_id,
                name,
                arguments,
            } => {
                let input: Value = serde_json::from_str(arguments).unwrap_or_else(|_| json!({}));
                push(
                    "assistant",
                    json!({"type": "tool_use", "id": call_id, "name": name, "input": input}),
                )
            }
            Item::ToolResult {
                call_id,
                output,
                is_error,
            } => push(
                "user",
                json!({"type": "tool_result", "tool_use_id": call_id, "content": output, "is_error": is_error}),
            ),
        }
    }
    out
}

pub fn body(req: &ModelRequest) -> Value {
    let mut b = json!({
        "model": req.model,
        "system": req.system,
        "messages": messages(req),
        "max_tokens": req.max_tokens,
        "stream": true,
    });
    if !req.tools.is_empty() {
        b["tools"] = Value::Array(
            req.tools
                .iter()
                .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.parameters}))
                .collect(),
        );
    }
    b
}

fn messages_url(base: &str) -> String {
    let base = base.trim_end_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    }
}

#[derive(Default)]
pub struct AnthropicDecoder {
    tool_blocks: BTreeMap<u64, (String, String, String)>,
    input_tokens: u64,
    stop: Option<FinishReason>,
    pub done: bool,
}

impl AnthropicDecoder {
    pub fn feed(
        &mut self,
        event: Option<&str>,
        data: &str,
    ) -> Result<Vec<ModelEvent>, ProviderError> {
        let v: Value = serde_json::from_str(data)
            .map_err(|e| ProviderError::Protocol(format!("{e}: {data}")))?;
        let kind = v
            .get("type")
            .and_then(Value::as_str)
            .or(event)
            .unwrap_or_default()
            .to_string();
        let mut out = Vec::new();
        match kind.as_str() {
            "message_start" => {
                self.input_tokens = v
                    .pointer("/message/usage/input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
            }
            "content_block_start" => {
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                let block = &v["content_block"];
                if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                    self.tool_blocks.insert(
                        index,
                        (
                            block
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .into(),
                            block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .into(),
                            String::new(),
                        ),
                    );
                } else if let Some(t) = block
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty())
                {
                    out.push(ModelEvent::TextDelta(t.into()));
                }
            }
            "content_block_delta" => {
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                let d = &v["delta"];
                match d.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(t) = d.get("text").and_then(Value::as_str) {
                            out.push(ModelEvent::TextDelta(t.into()));
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(t) = d.get("thinking").and_then(Value::as_str) {
                            out.push(ModelEvent::ReasoningDelta(t.into()));
                        }
                    }
                    Some("input_json_delta") => {
                        if let (Some(b), Some(p)) = (
                            self.tool_blocks.get_mut(&index),
                            d.get("partial_json").and_then(Value::as_str),
                        ) {
                            b.2.push_str(p);
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                if let Some((id, name, args)) = self.tool_blocks.remove(&index) {
                    let arguments = if args.trim().is_empty() {
                        "{}".to_string()
                    } else {
                        args
                    };
                    out.push(ModelEvent::ToolCall {
                        call_id: id,
                        name,
                        arguments,
                    });
                }
            }
            "message_delta" => {
                if let Some(r) = v.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    self.stop = Some(match r {
                        "tool_use" => FinishReason::ToolCalls,
                        "max_tokens" => FinishReason::Length,
                        "refusal" => FinishReason::Refusal,
                        _ => FinishReason::Stop,
                    });
                }
                if let Some(o) = v.pointer("/usage/output_tokens").and_then(Value::as_u64) {
                    out.push(ModelEvent::Usage {
                        input_tokens: self.input_tokens,
                        output_tokens: o,
                    });
                }
            }
            "message_stop" => out.extend(self.end()),
            "error" => {
                self.done = true;
                let msg = v
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("stream error");
                let status = if v.pointer("/error/type").and_then(Value::as_str)
                    == Some("overloaded_error")
                {
                    529
                } else {
                    500
                };
                return Err(ProviderError::Http {
                    status,
                    message: msg.into(),
                });
            }
            _ => {}
        }
        Ok(out)
    }

    pub fn end(&mut self) -> Vec<ModelEvent> {
        if self.done {
            return Vec::new();
        }
        self.done = true;
        vec![ModelEvent::Finished(
            self.stop.unwrap_or(FinishReason::Stop),
        )]
    }
}

#[async_trait::async_trait]
impl Provider for AnthropicProvider {
    async fn stream(&self, req: &ModelRequest) -> Result<EventStream, ProviderError> {
        let mut headers = self.cfg.headers.clone();
        headers
            .entry("anthropic-version".into())
            .or_insert_with(|| API_VERSION.into());
        let resp = post_json(
            &self.http,
            &messages_url(&self.cfg.base_url),
            &headers,
            &body(req),
        )
        .await?;
        let events = sse::events(Box::pin(resp.bytes_stream()));
        let stream = futures::stream::unfold(
            (
                Box::pin(events),
                AnthropicDecoder::default(),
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
                        Some(Ok(ev)) => match dec.feed(ev.event.as_deref(), &ev.data) {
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
                        None => queue.extend(dec.end()),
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

    #[test]
    fn alternates_roles_and_carries_tool_results_as_user() {
        let req = ModelRequest {
            model: "m".into(),
            system: "s".into(),
            items: vec![
                Item::user_text("run"),
                Item::Assistant { text: "Ok.".into() },
                Item::ToolCall {
                    call_id: "t1".into(),
                    name: "shell".into(),
                    arguments: "{\"command\":\"ls\"}".into(),
                },
                Item::ToolResult {
                    call_id: "t1".into(),
                    output: "a".into(),
                    is_error: false,
                },
                Item::user_text("and now?"),
            ],
            tools: vec![],
            max_tokens: 10,
        };
        let m = messages(&req);
        assert_eq!(m.len(), 3);
        assert_eq!(m[1]["content"][1]["type"], "tool_use");
        assert_eq!(m[1]["content"][1]["input"]["command"], "ls");
        assert_eq!(m[2]["content"][0]["type"], "tool_result");
        assert_eq!(m[2]["content"][1]["text"], "and now?");
    }

    #[test]
    fn url_handles_both_base_styles() {
        assert_eq!(
            messages_url("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(messages_url("http://h/v1/"), "http://h/v1/messages");
    }

    #[test]
    fn decodes_tool_use_stream() {
        let mut d = AnthropicDecoder::default();
        let mut evs = vec![];
        for (e, data) in [
            (
                "message_start",
                r#"{"type":"message_start","message":{"usage":{"input_tokens":7}}}"#,
            ),
            (
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#,
            ),
            (
                "content_block_start",
                r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"shell","input":{}}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"command\":\"ls\"}"}}"#,
            ),
            (
                "content_block_stop",
                r#"{"type":"content_block_stop","index":1}"#,
            ),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":4}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ] {
            evs.extend(d.feed(Some(e), data).unwrap());
        }
        assert_eq!(evs[0], ModelEvent::TextDelta("Hi".into()));
        assert_eq!(
            evs[1],
            ModelEvent::ToolCall {
                call_id: "t1".into(),
                name: "shell".into(),
                arguments: "{\"command\":\"ls\"}".into()
            }
        );
        assert_eq!(
            evs[2],
            ModelEvent::Usage {
                input_tokens: 7,
                output_tokens: 4
            }
        );
        assert_eq!(evs[3], ModelEvent::Finished(FinishReason::ToolCalls));
    }
}
