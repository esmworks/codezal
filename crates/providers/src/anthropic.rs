//! Anthropic Messages (`POST {base}/v1/messages`, streamed).

use std::collections::BTreeMap;

use futures::StreamExt;
use serde_json::{json, Value};

use crate::history::{Item, Part};
use crate::{
    post_for_json, post_json, search_prompt, sse, CacheUse, EventStream, FinishReason, ModelEvent,
    ModelRequest, Provider, ProviderConfig, ProviderError, SearchSupport, WebSearch, NO_WEB_SEARCH,
    SEARCH_MAX_TOKENS,
};

pub const API_VERSION: &str = "2023-06-01";
/// The beta that returns the short notes a model writes between tool calls ([`gives_updates`]).
const UPDATES_BETA: &str = "thinking-display-updates-2026-08-18";

/// Whether `model` writes the notes between its tool calls as thinking blocks, which come back empty unless asked
/// for with `display: "updates"`; without them a long turn says nothing to the person until it ends.
pub fn gives_updates(model: &str) -> bool {
    [
        "claude-fable-5",
        "claude-mythos-5-1",
        "claude-mythos-5-2",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
    ]
    .iter()
    .any(|m| model.contains(m))
}

pub struct AnthropicProvider {
    pub(crate) cfg: ProviderConfig,
    pub(crate) http: reqwest::Client,
}

/// A picture or document as the API's block; `None` for text.
fn media_block(p: &Part) -> Option<Value> {
    match p {
        Part::Image { mime_type, data } => Some(
            json!({"type": "image", "source": {"type": "base64", "media_type": mime_type, "data": data}}),
        ),
        Part::Document {
            mime_type, data, ..
        } => Some(
            json!({"type": "document", "source": {"type": "base64", "media_type": mime_type, "data": data}}),
        ),
        Part::Text { .. } => None,
    }
}

/// Messages must alternate user and assistant, so consecutive items of one side are merged into one message;
/// tool results travel in a user message.
pub fn messages(req: &ModelRequest) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut push = |role: &str, block: Value| {
        if let Some(content) = out
            .last_mut()
            .filter(|last| last.get("role").and_then(Value::as_str) == Some(role))
            .and_then(|last| last.get_mut("content"))
            .and_then(Value::as_array_mut)
        {
            content.push(block);
            return;
        }
        out.push(json!({"role": role, "content": [block]}));
    };
    for item in &req.items {
        match item {
            Item::User { content, .. } => {
                for p in content {
                    match p {
                        Part::Text { text } => push("user", json!({"type": "text", "text": text})),
                        _ => {
                            if let Some(block) = media_block(p) {
                                push("user", block);
                            }
                        }
                    }
                }
            }
            Item::Summary { .. } => push(
                "user",
                json!({"type": "text", "text": item.summary_message()}),
            ),
            Item::Reasoning {
                redacted: Some(data),
                ..
            } => push(
                "assistant",
                json!({"type": "redacted_thinking", "data": data}),
            ),
            Item::Reasoning {
                text,
                signature: Some(signature),
                ..
            } => push(
                "assistant",
                json!({"type": "thinking", "thinking": text, "signature": signature}),
            ),
            // Without a signature the API would refuse the block.
            Item::Reasoning { .. } => {}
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
                images,
            } => {
                let content = if images.is_empty() {
                    json!(output)
                } else {
                    // The API refuses empty text blocks.
                    let mut blocks: Vec<Value> = (!output.is_empty())
                        .then(|| json!({"type": "text", "text": output}))
                        .into_iter()
                        .collect();
                    blocks.extend(images.iter().filter_map(media_block));
                    Value::Array(blocks)
                };
                push(
                    "user",
                    json!({"type": "tool_result", "tool_use_id": call_id, "content": content, "is_error": is_error}),
                )
            }
        }
    }
    out
}

/// Asks the API to cache the prompt up to the block it is put on, for five minutes or an hour.
fn cache_mark(hour: bool) -> Value {
    if hour {
        json!({"type": "ephemeral", "ttl": "1h"})
    } else {
        json!({"type": "ephemeral"})
    }
}

/// The request body. Two cache breakpoints keep a long session from paying full price for its whole history on
/// every call: one after the system prompt, which also covers the tool definitions rendered before it, so that
/// part is reused even when the conversation changes; and one on the last block of the conversation, which the
/// next call (the same history plus a little more) reads back. Explicit marks are used rather than the top-level
/// `cache_control` field because endpoints that relay the Messages API do not all accept that field.
pub fn body(req: &ModelRequest) -> Value {
    let mut messages = messages(req);
    if let Some(block) = messages
        .last_mut()
        .and_then(|m| m["content"].as_array_mut())
        .and_then(|c| c.last_mut())
    {
        block["cache_control"] = cache_mark(req.cache_hour);
    }
    let mut b = json!({
        "model": req.model,
        "messages": messages,
        "max_tokens": req.max_tokens,
        "stream": true,
    });
    if !req.system.is_empty() {
        crate::set_field(
            &mut b,
            "system",
            json!([{"type": "text", "text": req.system, "cache_control": cache_mark(req.cache_hour)}]),
        );
    }
    if gives_updates(&req.model) {
        // The notes between tool calls, without the reasoning; asked for whatever the effort, as they are the
        // only words a long turn has before its answer.
        crate::set_field(
            &mut b,
            "thinking",
            json!({"type": "adaptive", "display": "updates"}),
        );
        if let Some(effort) = &req.effort {
            crate::set_field(&mut b, "output_config", json!({ "effort": effort }));
        }
    } else if let Some(effort) = &req.effort {
        // A summary of the reasoning is shown; without asking, current models send its blocks empty.
        crate::set_field(
            &mut b,
            "thinking",
            json!({"type": "adaptive", "display": "summarized"}),
        );
        crate::set_field(&mut b, "output_config", json!({ "effort": effort }));
    }
    if !req.tools.is_empty() {
        crate::set_field(
            &mut b,
            "tools",
            Value::Array(
                req.tools
                    .iter()
                    .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.parameters}))
                    .collect(),
            ),
        );
    }
    b
}

/// The body of a request that only keeps `req`'s cache alive: the same prompt, which the API reads from the cache
/// and does not answer. It refuses that with streaming, so `stream` is left out; nothing else changes, or the
/// prompt would not be the one cached.
pub fn keep_warm_body(req: &ModelRequest) -> Value {
    let mut b = body(req);
    if let Some(fields) = b.as_object_mut() {
        fields.remove("stream");
        fields.insert("max_tokens".into(), json!(0));
    }
    b
}

/// The prompt tokens a response's `usage` names.
fn cache_use(v: &Value) -> CacheUse {
    let n = |key: &str| {
        v.get("usage")
            .and_then(|u| u.get(key))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let (read, written) = (
        n("cache_read_input_tokens"),
        n("cache_creation_input_tokens"),
    );
    CacheUse {
        input_tokens: n("input_tokens") + read + written,
        cache_read_tokens: read,
        cache_write_tokens: written,
    }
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
    /// Reasoning blocks being streamed: their text and signature.
    thinking_blocks: BTreeMap<u64, (String, Option<String>)>,
    /// Whether the request asked for the notes between tool calls, so the text of a thinking block is one of them
    /// ([`ModelEvent::Update`]) and not reasoning.
    pub updates: bool,
    /// The whole prompt: uncached input plus what was written to and read from the cache.
    input_tokens: u64,
    cache_read: u64,
    cache_written: u64,
    stop: Option<FinishReason>,
    pub done: bool,
}

impl AnthropicDecoder {
    fn thinking_text(&self, text: String) -> ModelEvent {
        if self.updates {
            ModelEvent::Update(text)
        } else {
            ModelEvent::ReasoningDelta(text)
        }
    }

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
                // `input_tokens` counts only what came after the last cache breakpoint; the context in use is
                // the sum, and that is what the window share and compaction are measured against.
                let usage = |k: &str| {
                    v.pointer(&format!("/message/usage/{k}"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                };
                let (fresh, written, read) = (
                    usage("input_tokens"),
                    usage("cache_creation_input_tokens"),
                    usage("cache_read_input_tokens"),
                );
                self.input_tokens = fresh + written + read;
                self.cache_read = read;
                self.cache_written = written;
                tracing::debug!("prompt tokens: {fresh} new, {written} written to cache, {read} read from cache");
            }
            "content_block_start" => {
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                let block = v.get("content_block").unwrap_or(&crate::NULL);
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
                } else if block.get("type").and_then(Value::as_str) == Some("thinking") {
                    let text = block
                        .get("thinking")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if !text.is_empty() {
                        out.push(self.thinking_text(text.clone()));
                    }
                    let signature = block
                        .get("signature")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    self.thinking_blocks.insert(index, (text, signature));
                } else if block.get("type").and_then(Value::as_str) == Some("redacted_thinking") {
                    out.push(ModelEvent::Reasoning {
                        text: String::new(),
                        signature: None,
                        redacted: block
                            .get("data")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    });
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
                let d = v.get("delta").unwrap_or(&crate::NULL);
                match d.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(t) = d.get("text").and_then(Value::as_str) {
                            out.push(ModelEvent::TextDelta(t.into()));
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(t) = d.get("thinking").and_then(Value::as_str) {
                            if let Some(b) = self.thinking_blocks.get_mut(&index) {
                                b.0.push_str(t);
                            }
                            out.push(self.thinking_text(t.into()));
                        }
                    }
                    Some("signature_delta") => {
                        if let (Some(b), Some(s)) = (
                            self.thinking_blocks.get_mut(&index),
                            d.get("signature").and_then(Value::as_str),
                        ) {
                            b.1.get_or_insert_with(String::new).push_str(s);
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
                if let Some((text, signature)) = self.thinking_blocks.remove(&index) {
                    out.push(ModelEvent::Reasoning {
                        text,
                        signature,
                        redacted: None,
                    });
                }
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
                        cache_read_tokens: self.cache_read,
                        cache_write_tokens: self.cache_written,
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
                    message: crate::mask::mask(msg, &[]),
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

/// The web search tool's versions, newest first. The newer one filters results before they reach the model; models
/// and endpoints that do not know it refuse the request, and get the older one.
const SEARCH_TOOLS: [&str; 2] = ["web_search_20260209", "web_search_20250305"];

/// Searches one request may make.
const SEARCH_USES: u32 = 5;

/// Times a search the API paused is sent on: it pauses a long run of server tool calls and finishes it when the
/// answer so far is sent back.
const SEARCH_PAUSES: usize = 3;

/// The body of a search request: the question, the conversation so far when the API paused, and the search tool.
pub fn search_body(model: &str, tool: &str, messages: &[Value]) -> Value {
    json!({
        "model": model,
        "max_tokens": SEARCH_MAX_TOKENS,
        "messages": messages,
        "tools": [{"type": tool, "name": "web_search", "max_uses": SEARCH_USES}],
    })
}

/// Adds a response's answer and the pages its searches found to `found`; returns the error codes of searches that
/// failed. A failed search is a block in a successful response, not an HTTP error.
pub fn read_search(content: &[Value], found: &mut WebSearch) -> Vec<String> {
    let mut errors = Vec::new();
    // Text after anything else (a search, its results, reasoning) starts a new paragraph; so does the first text
    // of a response that goes on from a pause.
    let mut apart = true;
    for block in content {
        let kind = block.get("type").and_then(Value::as_str);
        if kind != Some("text") {
            apart = true;
        }
        match kind {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(Value::as_str) {
                    found.add_text(t, apart);
                    apart = false;
                }
            }
            Some("web_search_tool_result") => match block.get("content") {
                Some(Value::Array(results)) => {
                    for r in results {
                        found.add_source(
                            r.get("url").and_then(Value::as_str).unwrap_or_default(),
                            r.get("title").and_then(Value::as_str),
                            r.get("page_age").and_then(Value::as_str),
                        );
                    }
                }
                Some(error) => errors.push(
                    error
                        .get("error_code")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_string(),
                ),
                None => {}
            },
            _ => {}
        }
    }
    errors
}

impl AnthropicProvider {
    /// The config of a request: each key's headers with the API version, and for `model` the beta its body asks
    /// for added to any already set.
    fn request_cfg(&self, model: Option<&str>) -> ProviderConfig {
        let mut cfg = self.cfg.clone();
        for headers in std::iter::once(&mut cfg.headers).chain(cfg.spares.iter_mut()) {
            headers
                .entry("anthropic-version".into())
                .or_insert_with(|| API_VERSION.into());
            if model.is_some_and(gives_updates) {
                let beta = headers.entry("anthropic-beta".into()).or_default();
                if !beta.split(',').any(|b| b.trim() == UPDATES_BETA) {
                    if !beta.is_empty() {
                        beta.push(',');
                    }
                    beta.push_str(UPDATES_BETA);
                }
            }
        }
        cfg
    }

    async fn search_with(
        &self,
        model: &str,
        query: &str,
        tool: &str,
        session: Option<&str>,
    ) -> Result<WebSearch, ProviderError> {
        let url = messages_url(&self.cfg.base_url);
        let cfg = self.request_cfg(None);
        let mut messages = vec![json!({"role": "user", "content": search_prompt(query)})];
        let mut found = WebSearch::default();
        let mut errors = Vec::new();
        for pause in 0..=SEARCH_PAUSES {
            let v = post_for_json(
                &self.http,
                &url,
                &cfg,
                session,
                &search_body(model, tool, &messages),
            )
            .await?;
            let content = v
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            errors.extend(read_search(&content, &mut found));
            if v.get("stop_reason").and_then(Value::as_str) != Some("pause_turn")
                || pause == SEARCH_PAUSES
            {
                break;
            }
            // Sent back exactly as it came, reasoning included, with nothing after it: the API goes on from there.
            messages.push(json!({"role": "assistant", "content": content}));
        }
        found.answer = found.answer.trim().to_string();
        if found.answer.is_empty() {
            return Err(ProviderError::Protocol(if errors.is_empty() {
                "the web search gave no answer".into()
            } else {
                format!("the web search failed: {}", errors.join(", "))
            }));
        }
        Ok(found)
    }
}

#[async_trait::async_trait]
impl Provider for AnthropicProvider {
    fn search_support(&self) -> SearchSupport {
        crate::search_support(crate::is_anthropic(&self.cfg.base_url))
    }

    fn caches_marked_prompt(&self) -> bool {
        true
    }

    fn takes_pdf(&self) -> bool {
        crate::is_anthropic(&self.cfg.base_url)
    }

    async fn search_web(
        &self,
        model: &str,
        query: &str,
        session: Option<&str>,
    ) -> Result<WebSearch, ProviderError> {
        let mut refused = None;
        for tool in SEARCH_TOOLS {
            match self.search_with(model, query, tool, session).await {
                Err(e) if crate::refuses_search_tool(&e) => refused = Some(e),
                other => return other,
            }
        }
        Err(ProviderError::Protocol(match refused {
            Some(e) => format!("{NO_WEB_SEARCH}, or not for this model ({e})"),
            None => NO_WEB_SEARCH.into(),
        }))
    }

    async fn keep_warm(&self, req: &ModelRequest) -> Result<Option<CacheUse>, ProviderError> {
        let v = post_for_json(
            &self.http,
            &messages_url(&self.cfg.base_url),
            &self.request_cfg(Some(&req.model)),
            req.cache_key.as_deref(),
            &keep_warm_body(req),
        )
        .await?;
        Ok(Some(cache_use(&v)))
    }

    async fn stream(&self, req: &ModelRequest) -> Result<EventStream, ProviderError> {
        let cfg = self.request_cfg(Some(&req.model));
        let resp = post_json(
            &self.http,
            &messages_url(&self.cfg.base_url),
            &cfg,
            req.cache_key.as_deref(),
            &body(req),
        )
        .await?;
        let events = sse::events(Box::pin(resp.bytes_stream()));
        let stream = futures::stream::unfold(
            (
                Box::pin(events),
                AnthropicDecoder {
                    updates: gives_updates(&req.model),
                    ..Default::default()
                },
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
    use crate::testing::endpoint;

    fn provider(base: &str) -> AnthropicProvider {
        AnthropicProvider {
            cfg: ProviderConfig::with_key("a", crate::ApiType::Anthropic, base, "k"),
            http: crate::http_client(),
        }
    }

    fn answer(stop: &str, content: Value) -> (u16, Value) {
        (
            200,
            json!({"type": "message", "stop_reason": stop, "content": content}),
        )
    }

    #[test]
    fn a_search_gives_its_answer_its_pages_and_its_failures() {
        let content = vec![
            json!({"type": "server_tool_use", "id": "s1", "name": "web_search", "input": {"query": "rust"}}),
            json!({"type": "web_search_tool_result", "tool_use_id": "s1", "content": [
                {"type": "web_search_result", "url": "https://blog.rust-lang.org/", "title": "Rust Blog",
                 "page_age": "2 days ago", "encrypted_content": "x"},
                {"type": "web_search_result", "url": "https://blog.rust-lang.org/", "title": "Again"},
            ]}),
            json!({"type": "web_search_tool_result", "tool_use_id": "s2",
                   "content": {"type": "web_search_tool_result_error", "error_code": "max_uses_exceeded"}}),
            json!({"type": "text", "text": "Rust 1.99 is out", "citations": [{"type": "web_search_result_location"}]}),
            json!({"type": "text", "text": "."}),
        ];
        let mut found = WebSearch::default();
        let errors = read_search(&content, &mut found);
        assert_eq!(found.answer, "Rust 1.99 is out.");
        assert_eq!(found.sources.len(), 1);
        assert_eq!(found.sources[0].title, "Rust Blog");
        assert_eq!(found.sources[0].age.as_deref(), Some("2 days ago"));
        assert_eq!(errors, ["max_uses_exceeded"]);
    }

    #[tokio::test]
    async fn a_paused_search_is_sent_on_with_what_came_back() {
        let paused = json!([
            {"type": "thinking", "thinking": "look", "signature": "sig"},
            {"type": "text", "text": "Searching."},
        ]);
        let server = endpoint(vec![
            answer("pause_turn", paused.clone()),
            answer("end_turn", json!([{"type": "text", "text": "Done."}])),
        ])
        .await;
        let found = provider(&server.base)
            .search_web("m", "q", Some("ses-1"))
            .await
            .unwrap();
        assert_eq!(found.answer, "Searching.\n\nDone.");
        let heads = server.heads.lock().unwrap();
        assert!(heads
            .iter()
            .all(|h| h.contains("x-session-affinity: ses-1")
                && h.contains("accept: application/json")));
        let bodies = server.bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["tools"][0]["type"], SEARCH_TOOLS[0]);
        assert_eq!(bodies[0]["tools"][0]["max_uses"], SEARCH_USES);
        assert!(bodies[0].get("stream").is_none() && bodies[0].get("thinking").is_none());
        let messages = bodies[1]["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1], json!({"role": "assistant", "content": paused}));
    }

    #[tokio::test]
    async fn keeping_the_cache_warm_sends_the_same_prompt_for_no_answer() {
        let usage = json!({"id": "m", "type": "message", "role": "assistant", "content": [],
            "stop_reason": "max_tokens",
            "usage": {"input_tokens": 3, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 20,
                      "output_tokens": 0}});
        let server = endpoint(vec![(200, usage)]).await;
        let req = ModelRequest {
            model: "m".into(),
            system: "Be brief.".into(),
            items: vec![Item::user_text("hi")],
            tools: vec![],
            max_tokens: 1000,
            cache_key: Some("ses-1".into()),
            effort: Some("high".into()),
            cache_hour: false,
        };
        let used = provider(&server.base).keep_warm(&req).await.unwrap();
        assert_eq!(
            used,
            Some(CacheUse {
                input_tokens: 1023,
                cache_read_tokens: 1000,
                cache_write_tokens: 20
            })
        );
        let sent = server.bodies.lock().unwrap()[0].clone();
        let mut expected = body(&req);
        expected.as_object_mut().unwrap().remove("stream");
        expected["max_tokens"] = json!(0);
        assert_eq!(sent, expected);
        assert!(server.heads.lock().unwrap()[0].contains("x-session-affinity: ses-1"));
    }

    #[tokio::test]
    async fn the_older_search_tool_is_used_where_the_newer_is_refused() {
        let refusal = json!({"type": "error", "error": {"type": "invalid_request_error",
            "message": "tools.0: 'web_search_20260209' is not supported by this model"}});
        let server = endpoint(vec![
            (400, refusal.clone()),
            answer("end_turn", json!([{"type": "text", "text": "ok"}])),
        ])
        .await;
        let found = provider(&server.base)
            .search_web("m", "q", Some("ses-1"))
            .await
            .unwrap();
        assert_eq!(found.answer, "ok");
        assert_eq!(
            server.bodies.lock().unwrap()[1]["tools"][0]["type"],
            SEARCH_TOOLS[1]
        );

        let server = endpoint(vec![(400, refusal.clone()), (400, refusal)]).await;
        let e = provider(&server.base)
            .search_web("m", "q", Some("ses-1"))
            .await
            .unwrap_err();
        assert!(e.to_string().contains(NO_WEB_SEARCH), "{e}");
    }

    #[test]
    fn text_after_a_search_starts_a_paragraph_and_split_text_runs_on() {
        let content = vec![
            json!({"type": "text", "text": "Let me look that up."}),
            json!({"type": "server_tool_use", "id": "s1", "name": "web_search", "input": {}}),
            json!({"type": "web_search_tool_result", "tool_use_id": "s1", "content": []}),
            json!({"type": "text", "text": "Rust 1.99 "}),
            json!({"type": "text", "text": "is out", "citations": []}),
            json!({"type": "text", "text": "."}),
        ];
        let mut found = WebSearch::default();
        read_search(&content, &mut found);
        assert_eq!(found.answer, "Let me look that up.\n\nRust 1.99 is out.");
    }

    #[test]
    fn only_anthropics_own_endpoint_surely_searches() {
        assert_eq!(
            provider("https://api.anthropic.com").search_support(),
            SearchSupport::Own
        );
        assert_eq!(
            provider("https://api.moonshot.ai/anthropic").search_support(),
            SearchSupport::Relayed
        );
    }

    #[tokio::test]
    async fn a_refusal_not_about_the_search_tool_is_given_as_it_is() {
        let server = endpoint(vec![(
            404,
            json!({"type": "error", "error": {"type": "not_found_error", "message": "model: claude-x"}}),
        )])
        .await;
        let e = provider(&server.base)
            .search_web("claude-x", "q", None)
            .await
            .unwrap_err();
        assert!(matches!(e, ProviderError::Http { status: 404, .. }), "{e}");
        assert_eq!(server.bodies.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_search_that_only_failed_is_an_error() {
        let server = endpoint(vec![answer(
            "end_turn",
            json!([{"type": "web_search_tool_result", "tool_use_id": "s",
                    "content": {"type": "web_search_tool_result_error", "error_code": "too_many_requests"}}]),
        )])
        .await;
        let e = provider(&server.base)
            .search_web("m", "q", Some("ses-1"))
            .await
            .unwrap_err();
        assert!(e.to_string().contains("too_many_requests"), "{e}");
    }

    #[test]
    fn notes_between_tool_calls_are_asked_for_only_from_models_that_write_them() {
        let req = |model: &str, effort: Option<&str>| ModelRequest {
            model: model.into(),
            system: String::new(),
            items: vec![Item::user_text("go")],
            tools: vec![],
            max_tokens: 10,
            cache_key: None,
            effort: effort.map(str::to_string),
            cache_hour: false,
        };
        let updates = json!({"type": "adaptive", "display": "updates"});
        assert_eq!(body(&req("claude-fable-5-2", None))["thinking"], updates);
        let b = body(&req("claude-opus-5-5", Some("medium")));
        assert_eq!(b["thinking"], updates);
        assert_eq!(b["output_config"]["effort"], "medium");
        // An older model shows its reasoning's summary when it thinks, and is sent no thinking when it was not asked to.
        assert_eq!(
            body(&req("claude-opus-4-8", Some("high")))["thinking"]["display"],
            "summarized"
        );
        assert!(body(&req("claude-opus-4-8", None))
            .get("thinking")
            .is_none());
    }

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
                    name: "bash".into(),
                    arguments: "{\"command\":\"ls\"}".into(),
                },
                Item::ToolResult {
                    call_id: "t1".into(),
                    output: "a".into(),
                    is_error: false,
                    images: vec![],
                },
                Item::user_text("and now?"),
            ],
            tools: vec![],
            max_tokens: 10,
            cache_key: None,
            effort: None,
            cache_hour: false,
        };
        let m = messages(&req);
        assert_eq!(m.len(), 3);
        assert_eq!(m[1]["content"][1]["type"], "tool_use");
        assert_eq!(m[1]["content"][1]["input"]["command"], "ls");
        assert_eq!(m[2]["content"][0]["type"], "tool_result");
        assert_eq!(m[2]["content"][1]["text"], "and now?");
    }

    #[test]
    fn a_picture_a_tool_read_goes_inside_its_result() {
        let req = ModelRequest {
            model: "m".into(),
            system: "s".into(),
            items: vec![
                Item::user_text("look"),
                Item::ToolCall {
                    call_id: "t1".into(),
                    name: "read".into(),
                    arguments: "{}".into(),
                },
                Item::ToolResult {
                    call_id: "t1".into(),
                    output: "Read image file a.png".into(),
                    is_error: false,
                    images: vec![Part::Image {
                        mime_type: "image/png".into(),
                        data: "iVBO".into(),
                    }],
                },
            ],
            tools: vec![],
            max_tokens: 10,
            cache_key: None,
            effort: None,
            cache_hour: false,
        };
        let content = &messages(&req)[2]["content"][0]["content"];
        assert_eq!(content[0]["text"], "Read image file a.png");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "iVBO");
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
    fn pdfs_go_as_document_blocks_in_messages_and_tool_results() {
        let m = messages(&pdf_request());
        let doc = &m[0]["content"][1];
        assert_eq!(doc["type"], "document");
        assert_eq!(doc["source"]["media_type"], "application/pdf");
        assert_eq!(doc["source"]["data"], "JVBE");
        let result = &m[2]["content"][0]["content"];
        assert_eq!(result[1]["type"], "document");
    }

    #[test]
    fn marks_the_system_prompt_and_the_end_of_the_conversation_for_caching() {
        let mut req = ModelRequest {
            model: "m".into(),
            system: "s".into(),
            items: vec![
                Item::user_text("run"),
                Item::ToolCall {
                    call_id: "t1".into(),
                    name: "bash".into(),
                    arguments: "{}".into(),
                },
                Item::ToolResult {
                    call_id: "t1".into(),
                    output: "a".into(),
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
        let b = body(&req);
        assert_eq!(b["system"][0]["text"], "s");
        assert_eq!(b["system"][0]["cache_control"]["type"], "ephemeral");
        let marked: Vec<&Value> = b["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["content"].as_array().unwrap())
            .filter(|c| c.get("cache_control").is_some())
            .collect();
        assert_eq!(marked.len(), 1);
        assert_eq!(marked[0]["type"], "tool_result");
        assert!(
            marked[0]["cache_control"].get("ttl").is_none()
                && b["system"][0]["cache_control"].get("ttl").is_none()
        );
        // Asked for an hour, both marks say so: a longer one may not come after a shorter one.
        req.cache_hour = true;
        let hour = body(&req);
        assert_eq!(
            hour["system"][0]["cache_control"],
            json!({"type": "ephemeral", "ttl": "1h"})
        );
        let last = hour["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(
            last["cache_control"],
            json!({"type": "ephemeral", "ttl": "1h"})
        );
        req.cache_hour = false;
        req.system.clear();
        assert!(body(&req).get("system").is_none());
    }

    #[test]
    fn reasoning_blocks_are_collected_with_their_signature_and_sent_back() {
        let mut d = AnthropicDecoder::default();
        let mut evs = Vec::new();
        for line in [
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Look first."}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig1"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"opaque"}}"#,
            r#"{"type":"content_block_stop","index":1}"#,
        ] {
            evs.extend(d.feed(None, line).unwrap());
        }
        assert_eq!(
            evs,
            vec![
                ModelEvent::ReasoningDelta("Look first.".into()),
                ModelEvent::Reasoning {
                    text: "Look first.".into(),
                    signature: Some("sig1".into()),
                    redacted: None
                },
                ModelEvent::Reasoning {
                    text: String::new(),
                    signature: None,
                    redacted: Some("opaque".into())
                },
            ]
        );

        let req = ModelRequest {
            model: "m".into(),
            cache_hour: false,
            system: String::new(),
            items: vec![
                Item::user_text("go"),
                Item::Reasoning {
                    text: "Look first.".into(),
                    signature: Some("sig1".into()),
                    redacted: None,
                },
                Item::Reasoning {
                    text: String::new(),
                    signature: None,
                    redacted: Some("opaque".into()),
                },
                // Not replayable: no signature.
                Item::Reasoning {
                    text: "from another API".into(),
                    signature: None,
                    redacted: None,
                },
                Item::ToolCall {
                    call_id: "t1".into(),
                    name: "ls".into(),
                    arguments: "{}".into(),
                },
            ],
            tools: vec![],
            max_tokens: 10,
            cache_key: None,
            effort: Some("high".into()),
        };
        let b = body(&req);
        let content = &b["messages"][1]["content"];
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[0]["signature"], "sig1");
        assert_eq!(content[1]["type"], "redacted_thinking");
        assert_eq!(content[2]["type"], "tool_use");
        assert_eq!(content.as_array().unwrap().len(), 3);
        assert_eq!(b["thinking"]["type"], "adaptive");
        assert_eq!(b["output_config"]["effort"], "high");
    }

    #[test]
    fn context_counts_cached_input() {
        let mut d = AnthropicDecoder::default();
        d.feed(
            None,
            r#"{"type":"message_start","message":{"usage":{"input_tokens":20,"cache_creation_input_tokens":300,"cache_read_input_tokens":5000}}}"#,
        )
        .unwrap();
        let evs = d
            .feed(
                None,
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}"#,
            )
            .unwrap();
        assert_eq!(
            evs,
            [ModelEvent::Usage {
                input_tokens: 5320,
                output_tokens: 9,
                cache_read_tokens: 5000,
                cache_write_tokens: 300,
            }]
        );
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
                r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"bash","input":{}}}"#,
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
                name: "bash".into(),
                arguments: "{\"command\":\"ls\"}".into()
            }
        );
        assert_eq!(
            evs[2],
            ModelEvent::Usage {
                input_tokens: 7,
                output_tokens: 4,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
            }
        );
        assert_eq!(evs[3], ModelEvent::Finished(FinishReason::ToolCalls));
    }
}
