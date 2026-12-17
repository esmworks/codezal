//! Model provider clients.
//!
//! Each client takes a [`ModelRequest`] built from Codezal's own history and streams [`ModelEvent`]s back.
//! Secrets (API keys, extra headers) live only in [`ProviderConfig`] in memory.

pub mod anthropic;
pub mod chat;
pub mod documents;
pub mod history;
pub mod images;
mod keys;
pub mod mask;
pub mod models;
pub mod responses;
pub mod sse;
#[cfg(test)]
mod testing;

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use history::{Item, Part};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApiType {
    /// OpenAI Chat Completions, which most OpenAI-compatible endpoints serve.
    Chat,
    /// OpenAI Responses.
    Responses,
    /// Anthropic Messages.
    Anthropic,
}

impl ApiType {
    /// Maps ACP's `apiType` values. `openai` means Chat Completions, the widest-supported OpenAI dialect;
    /// the Responses API is asked for with `_openai-responses`.
    pub fn from_acp(s: &str) -> Option<ApiType> {
        match s {
            "openai" | "_openai-chat" | "chat" => Some(ApiType::Chat),
            "_openai-responses" | "responses" => Some(ApiType::Responses),
            "anthropic" => Some(ApiType::Anthropic),
            _ => None,
        }
    }
    pub fn as_acp(self) -> &'static str {
        match self {
            ApiType::Chat => "openai",
            ApiType::Responses => "_openai-responses",
            ApiType::Anthropic => "anthropic",
        }
    }
}

#[derive(Clone)]
pub struct ProviderConfig {
    pub id: String,
    pub api: ApiType,
    pub base_url: String,
    /// Sent with every request; holds the credential.
    pub headers: BTreeMap<String, String>,
    /// The headers of the provider's other keys, each used in place of `headers` when the keys before it are
    /// resting (see [`keys`]).
    pub spares: Vec<BTreeMap<String, String>>,
}

impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Header values are secrets; only their names are printed.
        f.debug_struct("ProviderConfig")
            .field("id", &self.id)
            .field("api", &self.api)
            .field("base_url", &self.base_url)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("spares", &self.spares.len())
            .finish()
    }
}

impl ProviderConfig {
    /// A config whose only credential is an API key, put in the header the API expects.
    pub fn with_key(id: &str, api: ApiType, base_url: &str, key: &str) -> Self {
        let mut headers = BTreeMap::new();
        match api {
            ApiType::Anthropic => {
                headers.insert("x-api-key".into(), key.into());
            }
            _ => {
                headers.insert("Authorization".into(), format!("Bearer {key}"));
            }
        }
        ProviderConfig {
            id: id.into(),
            api,
            base_url: base_url.trim_end_matches('/').into(),
            headers,
            spares: Vec::new(),
        }
    }

    /// The last characters of each key, its first key's first, to tell them apart without showing them.
    pub fn key_hints(&self) -> Vec<String> {
        keys::sets(self).into_iter().map(keys::hint).collect()
    }

    /// A config with several API keys, tried in this order when one reaches its limit; none gives no credential.
    pub fn with_keys(id: &str, api: ApiType, base_url: &str, keys: &[String]) -> Self {
        let mut cfg = match keys.first() {
            Some(k) => Self::with_key(id, api, base_url, k),
            None => ProviderConfig {
                id: id.into(),
                api,
                base_url: base_url.trim_end_matches('/').into(),
                headers: BTreeMap::new(),
                spares: Vec::new(),
            },
        };
        cfg.spares = keys
            .iter()
            .skip(1)
            .map(|k| Self::with_key(id, api, base_url, k).headers)
            .collect();
        cfg
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments object.
    pub parameters: Value,
}

#[derive(Debug, Clone)]
pub struct ModelRequest {
    pub model: String,
    pub system: String,
    pub items: Vec<Item>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: u32,
    /// Names the conversation, so a provider that routes requests to caches by key sends a session's requests
    /// to the same cache.
    pub cache_key: Option<String>,
    /// How hard the model should think: `low`, `medium`, `high`, `xhigh` or `max`. `None` leaves it to the
    /// provider's default.
    pub effort: Option<String>,
    /// Asks a provider that caches by marks to keep the prompt for an hour rather than five minutes: it costs more
    /// to write, and pays when the next call comes after a pause of five minutes to an hour.
    pub cache_hour: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    Stop,
    ToolCalls,
    Length,
    Refusal,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelEvent {
    TextDelta(String),
    ReasoningDelta(String),
    /// A short note the model writes for the person between its tool calls: what it found, what it does next. It
    /// arrives as the text of a thinking block, which is still sent back with the history as it came.
    Update(String),
    /// A finished reasoning block that has to be sent back with the history (see [`Item::Reasoning`]).
    Reasoning {
        text: String,
        signature: Option<String>,
        redacted: Option<String>,
    },
    /// A complete tool call; emitted once its arguments are fully streamed.
    ToolCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    Usage {
        /// All input, the cached part included.
        input_tokens: u64,
        output_tokens: u64,
        /// Input read from the provider's prompt cache.
        cache_read_tokens: u64,
        /// Input written to the cache for later requests.
        cache_write_tokens: u64,
    },
    Finished(FinishReason),
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum ProviderError {
    #[error("the provider rejected the credentials (HTTP {status}): {message}")]
    Auth { status: u16, message: String },
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("network error: {0}")]
    Network(String),
    #[error("unexpected response: {0}")]
    Protocol(String),
}

/// Phrases providers use when a request is larger than the model's context window or the server's size limit.
/// There is no common error code, so the message is what tells.
const OVERFLOW_PHRASES: &[&str] = &[
    "prompt is too long",
    "prompt too long",
    "request_too_large",
    "decoded body exceeds",
    "input is too long",
    "exceeds the context window",
    "maximum context length",
    "context window exceeded",
    "context_length_exceeded",
    "context length exceeded",
    "context window exceeds limit",
    "exceeded model token limit",
    "longer than the model's context length",
    "exceeds the available context size",
    "greater than the context length",
    "reduce the length of the messages",
    "maximum prompt length",
    "token limit exceeded",
    "too many tokens",
    "range of input length",
];

impl ProviderError {
    /// Whether the request was refused for being too large, which a shorter history can fix.
    pub fn is_context_overflow(&self) -> bool {
        let message = match self {
            ProviderError::Http { status: 413, .. } => return true,
            // Rate limits and server errors sometimes mention tokens too; they are not about size.
            ProviderError::Http { status, .. } if *status == 429 || *status >= 500 => return false,
            ProviderError::Http { message, .. } | ProviderError::Protocol(message) => message,
            _ => return false,
        };
        let message = message.to_lowercase();
        OVERFLOW_PHRASES.iter().any(|p| message.contains(p))
    }

    /// Whether Anthropic refused reasoning blocks sent back with the history, as it does once the conversation
    /// before them changed (another system prompt or tool set) or the block came from another model or account.
    /// Sending the history without them fixes it.
    pub fn is_reasoning_rejected(&self) -> bool {
        match self {
            ProviderError::Http {
                status: 400,
                message,
            } => {
                let m = message.to_lowercase();
                m.contains("thinking") && (m.contains("signature") || m.contains("block"))
            }
            _ => false,
        }
    }

    fn retryable(&self) -> bool {
        match self {
            ProviderError::Network(_) => true,
            ProviderError::Http { status, .. } => {
                *status == 429 || *status == 408 || *status >= 500
            }
            _ => false,
        }
    }
}

pub type EventStream = Pin<Box<dyn Stream<Item = Result<ModelEvent, ProviderError>> + Send>>;

/// What a web search through the provider found: the model's answer and the pages it drew on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebSearch {
    pub answer: String,
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub title: String,
    pub url: String,
    /// How old the page is, as the provider puts it ("2 days ago", a date), when it says.
    pub age: Option<String>,
}

impl WebSearch {
    /// Adds text to the answer, after a blank line when `apart` (it follows a search rather than continuing the
    /// text before it, which the API splits wherever a citation starts or ends).
    pub(crate) fn add_text(&mut self, text: &str, apart: bool) {
        if apart && !self.answer.trim().is_empty() {
            self.answer = format!("{}\n\n", self.answer.trim_end());
            self.answer.push_str(text.trim_start());
        } else {
            self.answer.push_str(text);
        }
    }

    /// Adds a page unless it is already listed; a title or age the first mention lacked is filled in.
    pub(crate) fn add_source(&mut self, url: &str, title: Option<&str>, age: Option<&str>) {
        if url.is_empty() {
            return;
        }
        let title = title.filter(|t| !t.trim().is_empty());
        if let Some(s) = self.sources.iter_mut().find(|s| s.url == url) {
            if s.title.is_empty() {
                s.title = title.unwrap_or_default().into();
            }
            if s.age.is_none() {
                s.age = age.map(str::to_string);
            }
            return;
        }
        self.sources.push(Source {
            title: title.unwrap_or_default().into(),
            url: url.into(),
            age: age.map(str::to_string),
        });
    }
}

/// Whether a provider can search the web itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchSupport {
    /// Its API has no web search.
    None,
    /// Its API has one, and this is the API's own endpoint, which has it.
    Own,
    /// Its API has one, but the endpoint is another service speaking that API, which often leaves it out.
    Relayed,
}

/// Said when a provider has no web search of its own.
pub const NO_WEB_SEARCH: &str = "this model provider has no web search of its own";

/// Most output a search answer may take. Some models think before answering, which counts against it.
pub(crate) const SEARCH_MAX_TOKENS: u32 = 8192;

/// What the model is asked in a search request.
pub(crate) fn search_prompt(query: &str) -> String {
    format!(
        "Search the web for: {query}\n\nAnswer from what the search finds, briefly, keeping the facts that matter \
         (names, versions, dates, numbers). Say so when the results do not answer it."
    )
}

#[async_trait::async_trait]
pub trait Provider: Send + Sync {
    async fn stream(&self, req: &ModelRequest) -> Result<EventStream, ProviderError>;

    /// Whether the provider can search the web itself, for [`Provider::search_web`].
    fn search_support(&self) -> SearchSupport {
        SearchSupport::None
    }

    /// Whether the endpoint is known to take PDFs: the API's own endpoint. Other services speaking the same API
    /// often refuse them, and a PDF they refuse makes every later request fail too.
    fn takes_pdf(&self) -> bool {
        false
    }

    /// Has `model` search the web for `query` with the provider's own search and answer from it, in a request
    /// of its own outside the conversation; `session` names the conversation as [`ModelRequest::cache_key`] does.
    async fn search_web(
        &self,
        _model: &str,
        _query: &str,
        _session: Option<&str>,
    ) -> Result<WebSearch, ProviderError> {
        Err(ProviderError::Protocol(NO_WEB_SEARCH.into()))
    }

    /// Whether the provider caches the prompt up to the marks a request carries and bills reading it at a fraction
    /// of its input: then a request that adds to the last one costs little for what they share.
    fn caches_marked_prompt(&self) -> bool {
        false
    }

    /// Sends `req` again for nothing but its prompt, so the provider's cache of it lives on; `None` when the
    /// provider has no such request, as a cache it keeps by itself needs none.
    async fn keep_warm(&self, _req: &ModelRequest) -> Result<Option<CacheUse>, ProviderError> {
        Ok(None)
    }
}

/// The prompt tokens of a request answered from the cache alone ([`Provider::keep_warm`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheUse {
    /// The whole prompt: what was not cached, what was written to the cache and what was read from it.
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

/// Builds the client for `cfg`.
pub fn make_provider(cfg: ProviderConfig, http: reqwest::Client) -> Arc<dyn Provider> {
    match cfg.api {
        ApiType::Chat => Arc::new(chat::ChatProvider { cfg, http }),
        ApiType::Responses => Arc::new(responses::ResponsesProvider { cfg, http }),
        ApiType::Anthropic => Arc::new(anthropic::AnthropicProvider { cfg, http }),
    }
}

/// A JSON null to borrow when a field of a streamed event is absent, so reading it finds nothing.
pub(crate) static NULL: Value = Value::Null;

/// Sets `key` on a request body that was built as a JSON object; a body that is not one is left as it is.
pub(crate) fn set_field(body: &mut Value, key: &str, value: Value) {
    if let Some(fields) = body.as_object_mut() {
        fields.insert(key.to_string(), value);
    }
}

/// HTTP client shared by providers. No overall timeout, since streams can run long; connecting is bounded.
#[expect(
    clippy::expect_used,
    reason = "the options are fixed, so the build fails only when the TLS backend cannot start, which no caller can recover from"
)]
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .user_agent(concat!("codezal/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("HTTP client")
}

const RETRIES: u32 = 3;

/// Headers naming the conversation a request belongs to. Gateways that spread requests over many servers use them
/// to send a conversation to the server that holds its cache, and some (OpenCode Go) refuse requests without one.
const SESSION_HEADERS: [&str; 2] = ["x-session-affinity", "x-opencode-session"];

/// The headers sent with a request: the configured ones, and the conversation's key in [`SESSION_HEADERS`] unless
/// the configuration sets them itself.
fn request_headers(
    headers: &BTreeMap<String, String>,
    session: Option<&str>,
) -> BTreeMap<String, String> {
    let mut all = headers.clone();
    if let Some(session) = session {
        for name in SESSION_HEADERS {
            if !headers.keys().any(|k| k.eq_ignore_ascii_case(name)) {
                all.insert(name.into(), session.into());
            }
        }
    }
    all
}

/// Sends a JSON POST and returns the response once the status is a success, retrying network errors, 408,
/// 429 and 5xx. 401 and 403 are returned at once as [`ProviderError::Auth`]: retrying a rejected key only
/// delays telling the user.
pub(crate) async fn post_json(
    http: &reqwest::Client,
    url: &str,
    cfg: &ProviderConfig,
    session: Option<&str>,
    body: &Value,
) -> Result<reqwest::Response, ProviderError> {
    post(http, url, cfg, session, body, "text/event-stream").await
}

/// [`post_json`] for a request answered with one JSON body rather than a stream.
pub(crate) async fn post_for_json(
    http: &reqwest::Client,
    url: &str,
    cfg: &ProviderConfig,
    session: Option<&str>,
    body: &Value,
) -> Result<Value, ProviderError> {
    let resp = post(http, url, cfg, session, body, "application/json").await?;
    let text = resp
        .text()
        .await
        .map_err(|e| ProviderError::Network(e.to_string()))?;
    serde_json::from_str(&text).map_err(|e| {
        ProviderError::Protocol(mask::mask(
            &format!(
                "the provider's answer is not JSON ({e}): {}",
                text.chars().take(500).collect::<String>()
            ),
            &keys::sets(cfg)
                .into_iter()
                .flat_map(secrets)
                .collect::<Vec<_>>(),
        ))
    })
}

async fn post(
    http: &reqwest::Client,
    url: &str,
    cfg: &ProviderConfig,
    session: Option<&str>,
    body: &Value,
    accept: &str,
) -> Result<reqwest::Response, ProviderError> {
    let sets = keys::sets(cfg);
    let mut at = keys::first(&cfg.id, &sets);
    let mut attempt = 0;
    // Each key is moved to at most once a call: a rest shorter than a round (`Retry-After: 0`) would otherwise
    // have the keys take turns without end. After that the usual retries, with their waits, go on.
    let mut moved = 0;
    loop {
        let key = sets.get(at).copied().unwrap_or(&cfg.headers);
        let headers = request_headers(key, session);
        let mut req = http.post(url).json(body).header("accept", accept);
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let (err, retry_after): (ProviderError, Option<Duration>) = match req.send().await {
            Err(e) => (
                ProviderError::Network(mask::mask(&e.to_string(), &secrets(&headers))),
                None,
            ),
            Ok(resp) if resp.status().is_success() => {
                keys::worked(&cfg.id, key);
                return Ok(resp);
            }
            Ok(resp) => {
                let status = resp.status().as_u16();
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .map(Duration::from_secs);
                let text = resp.text().await.unwrap_or_default();
                let message = mask::mask(&error_message(&text), &secrets(&headers));
                let err = if status == 401 || status == 403 {
                    ProviderError::Auth { status, message }
                } else {
                    ProviderError::Http { status, message }
                };
                (err, retry_after)
            }
        };
        // A key at its limit, or refused, rests, and the next key that is not resting is tried at once.
        if moved + 1 < sets.len() {
            if let Some(long) = keys::rest_for(&err, retry_after) {
                keys::rest(&cfg.id, key, long);
                if let Some(next) = keys::next(&cfg.id, &sets, at) {
                    tracing::warn!(
                        "key {} of `{}` stopped ({err}); trying the next of its {} keys",
                        keys::hint(key),
                        cfg.id,
                        sets.len()
                    );
                    at = next;
                    moved += 1;
                    continue;
                }
            }
        }
        attempt += 1;
        if !err.retryable() || attempt >= RETRIES {
            return Err(err);
        }
        let wait = retry_after
            .unwrap_or(Duration::from_millis(500 * 2u64.pow(attempt - 1)))
            .min(Duration::from_secs(20));
        tracing::warn!("provider request failed ({err}); retrying in {wait:?}");
        tokio::time::sleep(wait).await;
    }
}

/// The values of the headers that carry a credential, to be masked if an error echoes them.
pub(crate) fn secrets(headers: &BTreeMap<String, String>) -> Vec<&str> {
    headers
        .iter()
        .filter(|(k, _)| {
            let k = k.to_ascii_lowercase();
            ["auth", "key", "token", "secret"]
                .iter()
                .any(|w| k.contains(w))
        })
        .map(|(_, v)| v.as_str())
        .collect()
}

/// Pulls a readable message out of an error body, which is usually `{"error":{"message":...}}`.
fn error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .or_else(|| v.get("error"))
                .and_then(|m| m.as_str().map(str::to_string))
        })
        .unwrap_or_else(|| body.chars().take(500).collect())
}

/// Anthropic's own API, as opposed to the servers that speak its format.
pub(crate) fn is_anthropic(base_url: &str) -> bool {
    base_url.contains("://api.anthropic.com")
}

/// How [`Provider::search_support`] answers for an API that has a web search.
pub(crate) fn search_support(own: bool) -> SearchSupport {
    if own {
        SearchSupport::Own
    } else {
        SearchSupport::Relayed
    }
}

/// Whether a refused search request names the search tool, as the API does when the model or endpoint lacks that
/// tool or that version of it. Other refusals (an unknown model, a wrong address) are not about the search.
pub(crate) fn refuses_search_tool(e: &ProviderError) -> bool {
    matches!(e, ProviderError::Http { status: 400 | 404 | 422, message } if message.contains("web_search"))
}

/// A document as a data URL, the form OpenAI's APIs take its bytes in.
pub(crate) fn data_url(mime_type: &str, data: &str) -> String {
    format!("data:{mime_type};base64,{data}")
}

/// OpenAI's own API, as opposed to the many servers that speak its formats.
pub(crate) fn is_openai(base_url: &str) -> bool {
    base_url.contains("://api.openai.com")
}

/// `prompt_cache_key` for OpenAI: the session's cache key, within the 64 characters the API takes.
pub(crate) fn openai_cache_key(req: &ModelRequest, base_url: &str) -> Option<String> {
    if !is_openai(base_url) {
        return None;
    }
    req.cache_key.as_ref().map(|k| k.chars().take(64).collect())
}

/// The `reasoning_effort` OpenAI's APIs take for a configured effort. They know `low`, `medium` and `high`; the
/// higher levels some other APIs have are sent as `high`.
pub(crate) fn openai_effort(effort: &str) -> &str {
    match effort {
        "low" | "medium" | "high" => effort,
        _ => "high",
    }
}

/// Joins a base URL and a path without doubling or dropping the slash.
pub(crate) fn join(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_error_that_echoes_the_key_does_not_show_it() {
        let key = "gw-0123456789abcdefghij";
        let e = testing::endpoint(vec![(
            401,
            serde_json::json!({"error": {"message": format!("Invalid key {key}; also seen: sk-proj-abcdefghijkl")}}),
        )])
        .await;
        let headers = BTreeMap::from([
            ("authorization".to_string(), format!("Bearer {key}")),
            ("x-title".to_string(), "codezal desktop app".to_string()),
        ]);
        let cfg = ProviderConfig {
            headers,
            ..ProviderConfig::with_keys("p", ApiType::Chat, &e.base, &[])
        };
        let err = post_json(
            &reqwest::Client::new(),
            &e.base,
            &cfg,
            None,
            &serde_json::json!({}),
        )
        .await
        .unwrap_err();
        let text = err.to_string();
        assert!(
            matches!(err, ProviderError::Auth { status: 401, .. }),
            "{text}"
        );
        assert!(!text.contains(key) && !text.contains("sk-proj"), "{text}");
        assert!(text.ends_with("Invalid key •••; also seen: •••"), "{text}");
    }

    #[tokio::test]
    async fn a_key_at_its_limit_or_refused_gives_way_to_the_next() {
        let limited = serde_json::json!({"error": {"message": "Rate limit reached"}});
        let refused = serde_json::json!({"error": {"message": "Invalid key"}});
        let ok = serde_json::json!({"ok": true});
        let e = testing::endpoint(vec![
            (429, limited),
            (200, ok.clone()),
            (200, ok.clone()),
            (401, refused),
            (200, ok),
        ])
        .await;
        let keys = [
            "sk-first-000000000001".to_string(),
            "sk-second-00000000002".to_string(),
            "sk-third-000000000003".to_string(),
        ];
        let cfg = ProviderConfig::with_keys("rotation-test", ApiType::Chat, &e.base, &keys);
        let http = reqwest::Client::new();
        let body = serde_json::json!({});
        // The first key is at its limit: the second answers, and the next request starts with it.
        post_for_json(&http, &e.base, &cfg, None, &body)
            .await
            .unwrap();
        post_for_json(&http, &e.base, &cfg, None, &body)
            .await
            .unwrap();
        // The second is refused: the third answers.
        post_for_json(&http, &e.base, &cfg, None, &body)
            .await
            .unwrap();
        let heads = e.heads.lock().unwrap();
        let used: Vec<char> = heads
            .iter()
            .map(|h| {
                let at = h.find("bearer sk-").unwrap();
                h[at..].lines().next().unwrap().chars().last().unwrap()
            })
            .collect();
        assert_eq!(used, ['1', '2', '2', '2', '3']);
    }

    #[tokio::test]
    async fn keys_that_are_all_limited_do_not_take_turns_without_end() {
        let limited = serde_json::json!({"error": {"message": "Rate limit reached"}});
        let e = testing::endpoint(vec![(429, limited); 6]).await;
        let keys = [
            "sk-both-a-0000000001".to_string(),
            "sk-both-b-0000000002".to_string(),
        ];
        let cfg = ProviderConfig::with_keys("all-limited-test", ApiType::Chat, &e.base, &keys);
        let err = post_for_json(
            &reqwest::Client::new(),
            &e.base,
            &cfg,
            None,
            &serde_json::json!({}),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProviderError::Http { status: 429, .. }));
        // One move to the second key, then the usual retries on it.
        assert_eq!(e.heads.lock().unwrap().len(), 1 + RETRIES as usize);
    }

    #[test]
    fn debug_hides_header_values() {
        let c = ProviderConfig::with_key("p", ApiType::Chat, "http://x/v1/", "sk-secret");
        let s = format!("{c:?}");
        assert!(!s.contains("sk-secret"));
        assert_eq!(c.base_url, "http://x/v1");
    }

    #[test]
    fn requests_name_their_conversation_unless_configured_otherwise() {
        let mut configured = BTreeMap::new();
        configured.insert("X-OpenCode-Session".to_string(), "mine".to_string());
        let h = request_headers(&configured, Some("ses-1"));
        assert_eq!(h["x-session-affinity"], "ses-1");
        assert_eq!(h["X-OpenCode-Session"], "mine");
        assert!(!h.contains_key("x-opencode-session"));
        assert_eq!(request_headers(&BTreeMap::new(), None).len(), 0);
    }

    #[test]
    fn recognises_context_overflow() {
        let http = |status, message: &str| ProviderError::Http {
            status,
            message: message.into(),
        };
        assert!(
            http(400, "prompt is too long: 213462 tokens > 200000 maximum").is_context_overflow()
        );
        assert!(
            http(400, "Your input exceeds the context window of this model").is_context_overflow()
        );
        assert!(http(
            400,
            "This endpoint's maximum context length is 131072 tokens"
        )
        .is_context_overflow());
        assert!(http(413, "").is_context_overflow());
        assert!(ProviderError::Protocol("context_length_exceeded".into()).is_context_overflow());
        assert!(!http(429, "Too many tokens per minute").is_context_overflow());
        assert!(!http(400, "invalid tool schema").is_context_overflow());
        assert!(!ProviderError::Network("prompt too long".into()).is_context_overflow());
    }

    #[test]
    fn recognises_refused_reasoning_blocks() {
        let refused = ProviderError::Http {
            status: 400,
            message: "messages.5.content.0: Invalid `signature` in `thinking` block.".into(),
        };
        assert!(refused.is_reasoning_rejected());
        assert!(!ProviderError::Http {
            status: 400,
            message: "invalid tool schema".into()
        }
        .is_reasoning_rejected());
        assert_eq!(openai_effort("max"), "high");
        assert_eq!(openai_effort("low"), "low");
    }

    #[test]
    fn reads_error_messages() {
        assert_eq!(
            error_message(r#"{"error":{"message":"bad key"}}"#),
            "bad key"
        );
        assert_eq!(error_message("plain"), "plain");
    }
}
