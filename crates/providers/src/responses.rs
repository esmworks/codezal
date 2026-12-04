//! OpenAI Responses (`POST {base}/responses`, streamed, stateless: `store: false`).

use futures::StreamExt;
use serde_json::{json, Value};

use crate::history::{Item, Part};
use crate::{
    post_json, sse, EventStream, FinishReason, ModelEvent, ModelRequest, Provider, ProviderConfig,
    ProviderError,
};

pub struct ResponsesProvider {
    pub(crate) cfg: ProviderConfig,
    pub(crate) http: reqwest::Client,
}

pub fn input(req: &ModelRequest) -> Vec<Value> {
    req.items
        .iter()
        .filter_map(|item| match item {
            Item::User { content } => Some(json!({
                "role": "user",
                "content": content.iter().map(|p| match p {
                    Part::Text { text } => json!({"type": "input_text", "text": text}),
                    Part::Image { mime_type, data } => json!({"type": "input_image", "image_url": format!("data:{mime_type};base64,{data}")}),
                }).collect::<Vec<_>>(),
            })),
            Item::Assistant { text } if text.is_empty() => None,
            Item::Assistant { text } => Some(json!({
                "type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": text}],
            })),
            Item::ToolCall { call_id, name, arguments } => Some(json!({
                "type": "function_call", "call_id": call_id, "name": name, "arguments": arguments,
            })),
            Item::ToolResult { call_id, output, images, .. } => {
                let output = if images.is_empty() {
                    json!(output)
                } else {
                    let mut parts = vec![json!({"type": "input_text", "text": output})];
                    parts.extend(images.iter().filter_map(|p| match p {
                        Part::Image { mime_type, data } => Some(json!({"type": "input_image", "image_url": format!("data:{mime_type};base64,{data}")})),
                        Part::Text { .. } => None,
                    }));
                    Value::Array(parts)
                };
                Some(json!({"type": "function_call_output", "call_id": call_id, "output": output}))
            }
            Item::Reasoning { .. } => None,
            Item::Summary { text } => Some(json!({
                "role": "user",
                "content": [{"type": "input_text", "text": format!("Summary of the earlier conversation:\n{text}")}],
            })),
        })
        .collect()
}

pub fn body(req: &ModelRequest, base_url: &str) -> Value {
    let mut b = json!({
        "model": req.model,
        "instructions": req.system,
        "input": input(req),
        "stream": true,
        "store": false,
        "max_output_tokens": req.max_tokens,
    });
    if let Some(key) = crate::openai_cache_key(req, base_url) {
        b["prompt_cache_key"] = json!(key);
    }
    if let Some(effort) = &req.effort {
        b["reasoning"] = json!({"effort": crate::openai_effort(effort), "summary": "auto"});
    }
    if !req.tools.is_empty() {
        b["tools"] = Value::Array(
            req.tools
                .iter()
                .map(|t| json!({"type": "function", "name": t.name, "description": t.description, "parameters": t.parameters}))
                .collect(),
        );
    }
    b
}

#[derive(Default)]
pub struct ResponsesDecoder {
    saw_call: bool,
    pub done: bool,
}

impl ResponsesDecoder {
    pub fn feed(
        &mut self,
        event: Option<&str>,
        data: &str,
    ) -> Result<Vec<ModelEvent>, ProviderError> {
        if data.trim() == "[DONE]" {
            return Ok(self.end(None));
        }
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
            "response.output_text.delta" => {
                if let Some(d) = v.get("delta").and_then(Value::as_str) {
                    out.push(ModelEvent::TextDelta(d.into()));
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(d) = v.get("delta").and_then(Value::as_str) {
                    out.push(ModelEvent::ReasoningDelta(d.into()));
                }
            }
            "response.output_item.done" => {
                let item = &v["item"];
                if item.get("type").and_then(Value::as_str) == Some("function_call") {
                    self.saw_call = true;
                    out.push(ModelEvent::ToolCall {
                        call_id: item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                        name: item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                        arguments: item
                            .get("arguments")
                            .and_then(Value::as_str)
                            .unwrap_or("{}")
                            .into(),
                    });
                }
            }
            "response.completed" | "response.incomplete" => {
                let resp = &v["response"];
                if let Some(u) = resp.get("usage").filter(|u| !u.is_null()) {
                    let n = |p: &str| u.pointer(p).and_then(Value::as_u64).unwrap_or(0);
                    out.push(ModelEvent::Usage {
                        input_tokens: n("/input_tokens"),
                        output_tokens: n("/output_tokens"),
                        cache_read_tokens: n("/input_tokens_details/cached_tokens"),
                        cache_write_tokens: 0,
                    });
                }
                let incomplete = kind == "response.incomplete"
                    && resp
                        .pointer("/incomplete_details/reason")
                        .and_then(Value::as_str)
                        == Some("max_output_tokens");
                out.extend(self.end(incomplete.then_some(FinishReason::Length)));
            }
            "response.failed" | "error" => {
                let msg = v
                    .pointer("/response/error/message")
                    .or_else(|| v.get("message"))
                    .or_else(|| v.pointer("/error/message"))
                    .and_then(Value::as_str)
                    .unwrap_or("the response failed");
                self.done = true;
                return Err(ProviderError::Http {
                    status: 500,
                    message: msg.into(),
                });
            }
            _ => {}
        }
        Ok(out)
    }

    pub fn end(&mut self, reason: Option<FinishReason>) -> Vec<ModelEvent> {
        if self.done {
            return Vec::new();
        }
        self.done = true;
        let r = reason.unwrap_or(if self.saw_call {
            FinishReason::ToolCalls
        } else {
            FinishReason::Stop
        });
        vec![ModelEvent::Finished(r)]
    }
}

#[async_trait::async_trait]
impl Provider for ResponsesProvider {
    async fn stream(&self, req: &ModelRequest) -> Result<EventStream, ProviderError> {
        let url = crate::join(&self.cfg.base_url, "responses");
        let resp = post_json(
            &self.http,
            &url,
            &self.cfg.headers,
            req.cache_key.as_deref(),
            &body(req, &self.cfg.base_url),
        )
        .await?;
        let events = sse::events(Box::pin(resp.bytes_stream()));
        let stream = futures::stream::unfold(
            (
                Box::pin(events),
                ResponsesDecoder::default(),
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
                        None => queue.extend(dec.end(None)),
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
    fn maps_history_to_input_items() {
        let req = ModelRequest {
            model: "m".into(),
            system: "s".into(),
            items: vec![
                Item::user_text("hi"),
                Item::Assistant { text: "".into() },
                Item::ToolCall {
                    call_id: "c".into(),
                    name: "bash".into(),
                    arguments: "{}".into(),
                },
                Item::ToolResult {
                    call_id: "c".into(),
                    output: "o".into(),
                    is_error: false,
                    images: vec![],
                },
            ],
            tools: vec![],
            max_tokens: 10,
            cache_key: None,
            effort: None,
        };
        let i = input(&req);
        assert_eq!(i.len(), 3);
        assert_eq!(i[1]["type"], "function_call");
        assert_eq!(i[2]["type"], "function_call_output");
        assert_eq!(body(&req, "http://x")["store"], false);
        assert_eq!(i[2]["output"], "o");

        let mut req = req;
        if let Item::ToolResult { images, .. } = &mut req.items[3] {
            images.push(Part::Image {
                mime_type: "image/png".into(),
                data: "iVBO".into(),
            });
        }
        let out = &input(&req)[2]["output"];
        assert_eq!(out[0]["type"], "input_text");
        assert_eq!(out[1]["type"], "input_image");
        assert_eq!(out[1]["image_url"], "data:image/png;base64,iVBO");
    }

    #[test]
    fn decodes_text_call_and_completion() {
        let mut d = ResponsesDecoder::default();
        let mut evs = vec![];
        evs.extend(
            d.feed(
                None,
                r#"{"type":"response.output_text.delta","delta":"Hi"}"#,
            )
            .unwrap(),
        );
        evs.extend(d.feed(None, r#"{"type":"response.output_item.done","item":{"type":"function_call","call_id":"c1","name":"bash","arguments":"{\"command\":\"ls\"}"}}"#).unwrap());
        evs.extend(d.feed(None, r#"{"type":"response.completed","response":{"usage":{"input_tokens":5,"output_tokens":2}}}"#).unwrap());
        assert_eq!(evs[0], ModelEvent::TextDelta("Hi".into()));
        assert!(matches!(&evs[1], ModelEvent::ToolCall { name, .. } if name == "bash"));
        assert_eq!(
            evs.last(),
            Some(&ModelEvent::Finished(FinishReason::ToolCalls))
        );
        assert!(d
            .feed(
                None,
                r#"{"type":"response.failed","response":{"error":{"message":"boom"}}}"#
            )
            .is_err());
    }
}
