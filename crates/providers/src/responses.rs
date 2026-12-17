//! OpenAI Responses (`POST {base}/responses`, streamed, stateless: `store: false`).

use futures::StreamExt;
use serde_json::{json, Value};

use crate::history::{Item, Part};
use crate::{
    post_for_json, post_json, search_prompt, sse, EventStream, FinishReason, ModelEvent,
    ModelRequest, Provider, ProviderConfig, ProviderError, SearchSupport, WebSearch, NO_WEB_SEARCH,
    SEARCH_MAX_TOKENS,
};

pub struct ResponsesProvider {
    pub(crate) cfg: ProviderConfig,
    pub(crate) http: reqwest::Client,
}

/// A picture or document as an input part; `None` for text.
fn media_part(p: &Part) -> Option<Value> {
    match p {
        Part::Image { mime_type, data } => {
            Some(json!({"type": "input_image", "image_url": crate::data_url(mime_type, data)}))
        }
        Part::Document {
            mime_type,
            data,
            name,
            ..
        } => Some(
            json!({"type": "input_file", "filename": name, "file_data": crate::data_url(mime_type, data)}),
        ),
        Part::Text { .. } => None,
    }
}

pub fn input(req: &ModelRequest) -> Vec<Value> {
    req.items
        .iter()
        .filter_map(|item| match item {
            Item::User { content, .. } => Some(json!({
                "role": "user",
                "content": content.iter().filter_map(|p| match p {
                    Part::Text { text } => Some(json!({"type": "input_text", "text": text})),
                    _ => media_part(p),
                }).collect::<Vec<_>>(),
            })),
            Item::Assistant { text } if text.is_empty() => None,
            Item::Assistant { text } => Some(json!({
                "type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": text}],
            })),
            Item::ToolCall {
                call_id,
                name,
                arguments,
            } => Some(json!({
                "type": "function_call", "call_id": call_id, "name": name, "arguments": arguments,
            })),
            Item::ToolResult {
                call_id,
                output,
                images,
                ..
            } => {
                let output = if images.is_empty() {
                    json!(output)
                } else {
                    let mut parts = vec![json!({"type": "input_text", "text": output})];
                    parts.extend(images.iter().filter_map(media_part));
                    Value::Array(parts)
                };
                Some(json!({"type": "function_call_output", "call_id": call_id, "output": output}))
            }
            Item::Reasoning { .. } => None,
            Item::Summary { .. } => Some(json!({
                "role": "user",
                "content": [{"type": "input_text", "text": item.summary_message()}],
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
        crate::set_field(&mut b, "prompt_cache_key", json!(key));
    }
    if let Some(effort) = &req.effort {
        crate::set_field(
            &mut b,
            "reasoning",
            json!({"effort": crate::openai_effort(effort), "summary": "auto"}),
        );
    }
    if !req.tools.is_empty() {
        crate::set_field(
            &mut b,
            "tools",
            Value::Array(
                req.tools
                    .iter()
                    .map(|t| json!({"type": "function", "name": t.name, "description": t.description, "parameters": t.parameters}))
                    .collect(),
            ),
        );
    }
    b
}

/// The web search tool's names, current first; endpoints that predate it know the second.
const SEARCH_TOOLS: [&str; 2] = ["web_search", "web_search_preview"];

/// The body of a search request. The pages each search went through are asked for as well, for when the answer
/// cites none of them.
pub fn search_body(model: &str, query: &str, tool: &str) -> Value {
    let mut b = json!({
        "model": model,
        "input": search_prompt(query),
        "tools": [{"type": tool}],
        "store": false,
        "max_output_tokens": SEARCH_MAX_TOKENS,
    });
    if tool == "web_search" {
        crate::set_field(&mut b, "include", json!(["web_search_call.action.sources"]));
    }
    b
}

/// The answer of a search response and the pages behind it: those its text cites first, then the others the
/// searches went through.
pub fn read_search(v: &Value) -> Result<WebSearch, ProviderError> {
    if let Some(message) = v.pointer("/error/message").and_then(Value::as_str) {
        return Err(ProviderError::Protocol(format!(
            "the web search failed: {message}"
        )));
    }
    let output = v
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut found = WebSearch::default();
    let mut seen = Vec::new();
    for item in &output {
        match item.get("type").and_then(Value::as_str) {
            Some("message") => {
                // Each message is a paragraph of its own; its parts continue one another.
                let mut apart = true;
                for part in item
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if part.get("type").and_then(Value::as_str) != Some("output_text") {
                        continue;
                    }
                    if let Some(t) = part.get("text").and_then(Value::as_str) {
                        found.add_text(t, apart);
                        apart = false;
                    }
                    for a in part
                        .get("annotations")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if a.get("type").and_then(Value::as_str) == Some("url_citation") {
                            found.add_source(
                                a.get("url").and_then(Value::as_str).unwrap_or_default(),
                                a.get("title").and_then(Value::as_str),
                                None,
                            );
                        }
                    }
                }
            }
            Some("web_search_call") => {
                for s in item
                    .pointer("/action/sources")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    seen.push((
                        s.get("url")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        s.get("title").and_then(Value::as_str).map(str::to_string),
                    ));
                }
            }
            _ => {}
        }
    }
    for (url, title) in &seen {
        found.add_source(url, title.as_deref(), None);
    }
    found.answer = found.answer.trim().to_string();
    if found.answer.is_empty() {
        return Err(ProviderError::Protocol(
            "the web search gave no answer".into(),
        ));
    }
    Ok(found)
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
                let item = v.get("item").unwrap_or(&crate::NULL);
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
                let resp = v.get("response").unwrap_or(&crate::NULL);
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
                    message: crate::mask::mask(msg, &[]),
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
    fn search_support(&self) -> SearchSupport {
        crate::search_support(crate::is_openai(&self.cfg.base_url))
    }

    fn takes_pdf(&self) -> bool {
        crate::is_openai(&self.cfg.base_url)
    }

    async fn search_web(
        &self,
        model: &str,
        query: &str,
        session: Option<&str>,
    ) -> Result<WebSearch, ProviderError> {
        let url = crate::join(&self.cfg.base_url, "responses");
        let mut refused = None;
        for tool in SEARCH_TOOLS {
            let body = search_body(model, query, tool);
            match post_for_json(&self.http, &url, &self.cfg, session, &body).await {
                Err(e) if crate::refuses_search_tool(&e) => refused = Some(e),
                Err(e) => return Err(e),
                Ok(v) => return read_search(&v),
            }
        }
        Err(ProviderError::Protocol(match refused {
            Some(e) => format!("{NO_WEB_SEARCH}, or not for this model ({e})"),
            None => NO_WEB_SEARCH.into(),
        }))
    }

    async fn stream(&self, req: &ModelRequest) -> Result<EventStream, ProviderError> {
        let url = crate::join(&self.cfg.base_url, "responses");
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
    use crate::testing::endpoint;

    #[test]
    fn a_search_lists_the_cited_pages_then_the_others_it_went_through() {
        let v = json!({"output": [
            {"type": "web_search_call", "status": "completed", "action": {"type": "search", "query": "rust",
             "sources": [{"type": "url", "url": "https://a.example/"}, {"type": "url", "url": "https://b.example/"}]}},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": " Rust 1.99. ",
             "annotations": [{"type": "url_citation", "url": "https://b.example/", "title": "B",
                              "start_index": 0, "end_index": 4}]}]},
        ]});
        let found = read_search(&v).unwrap();
        assert_eq!(found.answer, "Rust 1.99.");
        let two = json!({"output": [
            {"type": "message", "content": [{"type": "output_text", "text": "Looking."}]},
            {"type": "message", "content": [{"type": "output_text", "text": "Rust "},
                                             {"type": "output_text", "text": "1.99."}]},
        ]});
        assert_eq!(read_search(&two).unwrap().answer, "Looking.\n\nRust 1.99.");
        let urls: Vec<&str> = found.sources.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(urls, ["https://b.example/", "https://a.example/"]);
        assert_eq!(found.sources[0].title, "B");
        assert!(read_search(&json!({"error": {"message": "boom"}})).is_err());
        assert!(read_search(&json!({"output": []})).is_err());
    }

    #[tokio::test]
    async fn a_refusal_not_about_the_search_tool_is_given_as_it_is() {
        let server = endpoint(vec![(
            400,
            json!({"error": {"message": "The model `x` does not exist"}}),
        )])
        .await;
        let p = ResponsesProvider {
            cfg: ProviderConfig::with_key("o", crate::ApiType::Responses, &server.base, "k"),
            http: crate::http_client(),
        };
        let e = p.search_web("x", "q", None).await.unwrap_err();
        assert!(matches!(e, ProviderError::Http { status: 400, .. }), "{e}");
        assert_eq!(server.bodies.lock().unwrap().len(), 1);
        let own = ResponsesProvider {
            cfg: ProviderConfig::with_key(
                "o",
                crate::ApiType::Responses,
                "https://api.openai.com/v1",
                "k",
            ),
            http: crate::http_client(),
        };
        assert_eq!(own.search_support(), SearchSupport::Own);
    }

    #[tokio::test]
    async fn an_endpoint_without_the_current_search_tool_gets_the_older_one() {
        let server = endpoint(vec![
            (400, json!({"error": {"message": "Unsupported tool type: web_search"}})),
            (200, json!({"output": [{"type": "message", "content": [{"type": "output_text", "text": "ok"}]}]})),
        ])
        .await;
        let p = ResponsesProvider {
            cfg: ProviderConfig::with_key("o", crate::ApiType::Responses, &server.base, "k"),
            http: crate::http_client(),
        };
        assert_eq!(p.search_support(), SearchSupport::Relayed);
        assert_eq!(p.search_web("m", "q", None).await.unwrap().answer, "ok");
        let bodies = server.bodies.lock().unwrap();
        assert_eq!(bodies[0]["tools"][0]["type"], "web_search");
        assert_eq!(bodies[0]["include"][0], "web_search_call.action.sources");
        assert_eq!(bodies[1]["tools"][0]["type"], "web_search_preview");
        assert!(bodies[1].get("include").is_none());
        assert_eq!(bodies[1]["store"], false);
    }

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
            cache_hour: false,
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

    fn pdf_request() -> ModelRequest {
        let pdf = || Part::Document {
            mime_type: "application/pdf".into(),
            data: "JVBE".into(),
            name: "spec.pdf".into(),
            pages: 1,
        };
        ModelRequest {
            model: "m".into(),
            cache_hour: false,
            system: "s".into(),
            items: vec![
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
            ],
            tools: vec![],
            max_tokens: 10,
            cache_key: None,
            effort: None,
        }
    }

    #[test]
    fn pdfs_go_as_input_files_in_messages_and_call_outputs() {
        let i = input(&pdf_request());
        let file = &i[0]["content"][1];
        assert_eq!(file["type"], "input_file");
        assert_eq!(file["filename"], "spec.pdf");
        assert_eq!(file["file_data"], "data:application/pdf;base64,JVBE");
        assert_eq!(i[2]["output"][1]["type"], "input_file");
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
