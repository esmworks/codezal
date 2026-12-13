//! `web_search`: a search of the web made by the model provider itself, in a request of its own, so nothing but
//! the provider already in use is needed.

use std::time::Duration;

use codezal_protocol::acp::ToolKind;
use codezal_providers::{ProviderError, SearchSupport, ToolSpec, WebSearch, NO_WEB_SEARCH};
use serde_json::{json, Value};

use crate::untrusted::{self, Source};
use crate::{Tool, ToolContext, ToolOutput};

pub const NAME: &str = "web_search";

/// How long a search may take. The provider searches, reads and writes an answer, which takes a while but not
/// longer than this.
const TIMEOUT: Duration = Duration::from_secs(180);

pub struct WebSearchTool;

#[async_trait::async_trait]
impl Tool for WebSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: "Search the web and get a short answer with the pages it came from. Use it for what may \
                          have changed since your training or what you do not know: current versions, recent \
                          releases and events, error messages, documentation. Ask one specific question per \
                          search. Read a page it lists with web_fetch when you need more than the answer."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "What to search for"}
                },
                "required": ["query"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Fetch
    }
    /// Each search is a model request of its own and a search the provider charges for.
    fn needs_permission(&self) -> bool {
        true
    }
    fn title(&self, args: &Value) -> String {
        format!(
            "Search the web: {}",
            args.get("query").and_then(Value::as_str).unwrap_or("")
        )
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if query.is_empty() {
            return ToolOutput::error("query is required");
        }
        let Some(model) = ctx
            .model
            .as_ref()
            .filter(|m| m.provider.search_support() != SearchSupport::None)
        else {
            return ToolOutput::error(NO_WEB_SEARCH);
        };
        let search = model
            .provider
            .search_web(&model.model, query, model.session.as_deref());
        tokio::select! {
            r = tokio::time::timeout(TIMEOUT, search) => match r {
                // The answer is the provider's model's, but made of what the pages it found say.
                Ok(Ok(found)) => ToolOutput::ok(untrusted::wrap(
                    Source::Web,
                    &format!("a web search for {query}"),
                    &text(&found),
                )),
                // The provider's own words for a search that gave nothing; an HTTP or network failure is named.
                Ok(Err(ProviderError::Protocol(why))) => ToolOutput::error(why),
                Ok(Err(e)) => ToolOutput::error(format!("the web search failed: {e}")),
                Err(_) => ToolOutput::error(format!(
                    "the web search took longer than {} seconds",
                    TIMEOUT.as_secs()
                )),
            },
            _ = ctx.cancel.cancelled() => ToolOutput::error("stopped"),
        }
    }
}

/// The answer, then its pages one per line.
fn text(found: &WebSearch) -> String {
    let mut out = found.answer.clone();
    if !found.sources.is_empty() {
        out.push_str("\n\nSources:");
        for s in &found.sources {
            out.push_str("\n- ");
            if !s.title.is_empty() {
                out.push_str(&s.title);
                out.push_str(": ");
            }
            out.push_str(&s.url);
            if let Some(age) = &s.age {
                out.push_str(&format!(" ({age})"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use codezal_providers::{EventStream, ModelRequest, Provider, ProviderError, Source};
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::SessionModel;

    /// A provider whose search answers at once, or never when `answer` is `None`.
    struct Fake {
        searches: bool,
        answer: Option<WebSearch>,
        asked: Mutex<Vec<(String, String)>>,
    }

    #[async_trait::async_trait]
    impl Provider for Fake {
        async fn stream(&self, _: &ModelRequest) -> Result<EventStream, ProviderError> {
            unreachable!()
        }
        fn search_support(&self) -> SearchSupport {
            if self.searches {
                SearchSupport::Own
            } else {
                SearchSupport::None
            }
        }
        async fn search_web(
            &self,
            model: &str,
            query: &str,
            _session: Option<&str>,
        ) -> Result<WebSearch, ProviderError> {
            self.asked
                .lock()
                .unwrap()
                .push((model.into(), query.into()));
            match &self.answer {
                Some(a) => Ok(a.clone()),
                None => std::future::pending().await,
            }
        }
    }

    fn ctx(provider: Option<Arc<Fake>>) -> ToolContext {
        ToolContext {
            sandbox: None,
            cwd: std::env::temp_dir(),
            cancel: CancellationToken::new(),
            reaper: None,
            env: Vec::new(),
            image_input: true,
            pdf_input: true,
            jobs: Default::default(),
            model: provider.map(|p| SessionModel {
                provider: p,
                model: "m1".into(),
                session: Some("ses-1".into()),
            }),
        }
    }

    fn fake(searches: bool, answer: Option<WebSearch>) -> Arc<Fake> {
        Arc::new(Fake {
            searches,
            answer,
            asked: Mutex::new(Vec::new()),
        })
    }

    #[tokio::test]
    async fn gives_the_answer_and_its_pages_from_the_sessions_model() {
        let p = fake(
            true,
            Some(WebSearch {
                answer: "Rust 1.99 is out.".into(),
                sources: vec![
                    Source {
                        title: "Rust Blog".into(),
                        url: "https://blog.rust-lang.org/".into(),
                        age: Some("2 days ago".into()),
                    },
                    Source {
                        title: String::new(),
                        url: "https://b.example/".into(),
                        age: None,
                    },
                ],
            }),
        );
        let out = WebSearchTool
            .run(json!({"query": " latest rust "}), &ctx(Some(p.clone())))
            .await;
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text.starts_with("<<<UNTRUSTED_WEB_CONTENT id=")
                && out
                    .text
                    .lines()
                    .next()
                    .unwrap()
                    .ends_with(" source=a web search for latest rust>>>"),
            "{}",
            out.text
        );
        assert_eq!(
            untrusted::unwrap(&out.text),
            "Rust 1.99 is out.\n\nSources:\n- Rust Blog: https://blog.rust-lang.org/ (2 days ago)\n- https://b.example/"
        );
        assert_eq!(
            *p.asked.lock().unwrap(),
            [("m1".to_string(), "latest rust".to_string())]
        );
    }

    #[tokio::test]
    async fn says_so_where_the_provider_cannot_search() {
        let out = WebSearchTool
            .run(json!({"query": "x"}), &ctx(Some(fake(false, None))))
            .await;
        assert!(out.is_error && out.text == NO_WEB_SEARCH, "{}", out.text);
        let out = WebSearchTool.run(json!({"query": "x"}), &ctx(None)).await;
        assert!(out.is_error && out.text == NO_WEB_SEARCH);
        let out = WebSearchTool.run(json!({}), &ctx(None)).await;
        assert!(out.is_error && out.text == "query is required");
        let failing = Arc::new(Failing);
        let c = ToolContext {
            sandbox: None,
            model: Some(SessionModel {
                provider: failing,
                model: "m".into(),
                session: None,
            }),
            ..ctx(None)
        };
        let out = WebSearchTool.run(json!({"query": "x"}), &c).await;
        assert_eq!(out.text, "the web search failed: too_many_requests");
        let out = WebSearchTool.run(json!({"query": "http"}), &c).await;
        assert!(
            out.text.starts_with("the web search failed: HTTP 500"),
            "{}",
            out.text
        );
    }

    /// A provider whose searches fail: with a reason of its own, or with HTTP 500 for the query `http`.
    struct Failing;

    #[async_trait::async_trait]
    impl Provider for Failing {
        async fn stream(&self, _: &ModelRequest) -> Result<EventStream, ProviderError> {
            unreachable!()
        }
        fn search_support(&self) -> SearchSupport {
            SearchSupport::Relayed
        }
        async fn search_web(
            &self,
            _model: &str,
            query: &str,
            _session: Option<&str>,
        ) -> Result<WebSearch, ProviderError> {
            Err(if query == "http" {
                ProviderError::Http {
                    status: 500,
                    message: "down".into(),
                }
            } else {
                ProviderError::Protocol("the web search failed: too_many_requests".into())
            })
        }
    }

    #[tokio::test]
    async fn empty_query_is_refused() {
        let out = WebSearchTool.run(json!({}), &ctx(None)).await;
        assert!(out.is_error && out.text == "query is required");
    }

    #[tokio::test]
    async fn a_stopped_search_ends_at_once() {
        let c = ctx(Some(fake(true, None)));
        let cancel = c.cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            cancel.cancel();
        });
        let out = WebSearchTool.run(json!({"query": "x"}), &c).await;
        assert!(out.is_error && out.text == "stopped", "{}", out.text);
    }
}
