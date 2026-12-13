//! Search engines `web_search` can use in place of the provider's own search: for a provider that has none, or for
//! a person who would rather search somewhere they chose. A SearXNG instance, often the person's own, or Brave's
//! Search API with a key of theirs. Each gives a list of pages, not an answer written from them.

use std::fmt;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use reqwest::{redirect, StatusCode, Url};
use serde_json::Value;

use crate::fetch::{failure, read_body};

/// Brave's web search endpoint.
pub const BRAVE_URL: &str = "https://api.search.brave.com/res/v1/web/search";
/// How long a search may take: an engine answers in a second or two, a slow instance in a few more.
const TIMEOUT: Duration = Duration::from_secs(20);
/// How many results the model gets: enough to pick from, few enough to read.
const MOST_RESULTS: usize = 10;
/// How much of an engine's error answer comes with its status.
const ERROR_BODY_CHARS: usize = 300;

/// A search engine of the config's `searchEngine`.
#[derive(Clone, PartialEq, Eq)]
pub enum Engine {
    /// A SearXNG instance by its root address; the search is at `<root>/search`.
    Searxng { url: String },
    /// Brave's Search API, with the key it needs (`None` when none was found) and its address, which only tests
    /// change.
    Brave { key: Option<String>, url: String },
}

/// Written without the key, which must not reach a log.
impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Engine::Searxng { url } => f.debug_struct("Searxng").field("url", url).finish(),
            Engine::Brave { key, url } => f
                .debug_struct("Brave")
                .field("key", &key.as_ref().map(|_| "…"))
                .field("url", url)
                .finish(),
        }
    }
}

impl Engine {
    /// A SearXNG instance from the address the person wrote: http or https, with or without a trailing `/search`.
    pub fn searxng(raw: &str) -> Result<Engine, String> {
        let mut url = Url::parse(raw.trim())
            .map_err(|e| format!("`{}` is not an address ({e})", raw.trim()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("`{}` is not an http or https address", raw.trim()));
        }
        url.set_query(None);
        url.set_fragment(None);
        let root = url.as_str().trim_end_matches('/');
        let root = root.strip_suffix("/search").unwrap_or(root);
        Ok(Engine::Searxng {
            url: root.trim_end_matches('/').to_string(),
        })
    }

    /// Brave's Search API with a key, or none found.
    pub fn brave(key: Option<String>) -> Engine {
        Engine::Brave {
            key,
            url: BRAVE_URL.into(),
        }
    }

    /// The engine's name, as the model and the person see it.
    pub fn name(&self) -> &'static str {
        match self {
            Engine::Searxng { .. } => "SearXNG",
            Engine::Brave { .. } => "Brave Search",
        }
    }
}

/// A page a search found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Searches with an engine: its pages, or why there are none, in words for the model.
pub async fn search(engine: &Engine, query: &str) -> Result<Vec<Found>, String> {
    match engine {
        Engine::Searxng { url } => searxng(url, query).await,
        Engine::Brave { key, url } => {
            let key = key.as_deref().ok_or(
                "Brave Search needs a key: set BRAVE_SEARCH_API_KEY, or `apiKeyEnv` or `apiKeyCommand` in the \
                 config's `searchEngine`",
            )?;
            brave(url, key, query).await
        }
    }
}

async fn searxng(root: &str, query: &str) -> Result<Vec<Found>, String> {
    // An instance often sends http to https, and a proxy in front of it may move it.
    let client = client(redirect::Policy::limited(5))?;
    let shown = "the SearXNG instance";
    let response = client
        .get(format!("{root}/search"))
        .query(&[("q", query), ("format", "json")])
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| failure(shown, &e, TIMEOUT))?;
    let status = response.status();
    let body = read_body(response, shown, TIMEOUT).await?;
    // SearXNG answers 403 to a format its settings leave out, and JSON is left out by default.
    let refuses_json =
        "the SearXNG instance does not answer in JSON: add `json` to `search.formats` in its \
                        settings.yml";
    if status == StatusCode::FORBIDDEN {
        return Err(refuses_json.into());
    }
    if !status.is_success() {
        return Err(format!(
            "the SearXNG instance answered HTTP {status}: {}",
            excerpt(&body)
        ));
    }
    let value: Value = serde_json::from_slice(&body).map_err(|_| refuses_json.to_string())?;
    Ok(parse_searxng(&value))
}

async fn brave(url: &str, key: &str, query: &str) -> Result<Vec<Found>, String> {
    // Not followed: the key goes in a header that a redirect would carry to wherever it points.
    let client = client(redirect::Policy::none())?;
    let shown = "Brave Search";
    let response = client
        .get(url)
        .query(&[
            ("q", query),
            ("count", &MOST_RESULTS.to_string()),
            ("text_decorations", "false"),
        ])
        .header(reqwest::header::ACCEPT, "application/json")
        .header("x-subscription-token", key)
        .send()
        .await
        .map_err(|e| failure(shown, &e, TIMEOUT))?;
    let status = response.status();
    let body = read_body(response, shown, TIMEOUT).await?;
    match status.as_u16() {
        200..=299 => {}
        401 | 403 => return Err(format!("Brave Search refused the key (HTTP {status})")),
        429 => {
            return Err(format!(
                "Brave Search's limit for the key was reached (HTTP {status}); search again later"
            ))
        }
        _ => {
            return Err(format!(
                "Brave Search answered HTTP {status}: {}",
                excerpt(&body)
            ))
        }
    }
    let value: Value = serde_json::from_slice(&body)
        .map_err(|e| format!("Brave Search's answer is not JSON ({e})"))?;
    Ok(parse_brave(&value))
}

fn client(policy: redirect::Policy) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(crate::fetch::USER_AGENT)
        .redirect(policy)
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| format!("cannot search: {e}"))
}

/// SearXNG's answer: `results[].{title, url, content}`.
fn parse_searxng(value: &Value) -> Vec<Found> {
    rows(value.get("results"), "content")
}

/// Brave's answer: `web.results[].{title, url, description}`.
fn parse_brave(value: &Value) -> Vec<Found> {
    rows(
        value.get("web").and_then(|w| w.get("results")),
        "description",
    )
}

/// The results with a web address, the first [`MOST_RESULTS`] of them; a title missing is the address.
fn rows(results: Option<&Value>, snippet: &str) -> Vec<Found> {
    results
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let url = r.get("url").and_then(Value::as_str)?;
            let parsed = Url::parse(url).ok()?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return None;
            }
            let title = plain(r.get("title").and_then(Value::as_str).unwrap_or(""));
            Some(Found {
                title: if title.is_empty() { url.into() } else { title },
                url: url.into(),
                snippet: plain(r.get(snippet).and_then(Value::as_str).unwrap_or("")),
            })
        })
        .take(MOST_RESULTS)
        .collect()
}

static TAG: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"<[^>]*>").ok());
static ENTITY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"&(#[0-9]{1,7}|#[xX][0-9a-fA-F]{1,6}|[a-zA-Z]{2,6});").ok());

/// Text without the markup engines leave in titles and snippets (`<strong>` around the words searched for,
/// `&amp;`), on one line.
fn plain(s: &str) -> String {
    let s = match &*TAG {
        Some(tag) => tag.replace_all(s, ""),
        None => s.into(),
    };
    let s = match &*ENTITY {
        Some(entity) => entity.replace_all(&s, |c: &regex::Captures| {
            let name = c.get(1).map_or("", |m| m.as_str());
            let code = match name.strip_prefix('#') {
                Some(n) => match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => n.parse().ok(),
                },
                None => match name {
                    "amp" => Some(u32::from('&')),
                    "lt" => Some(u32::from('<')),
                    "gt" => Some(u32::from('>')),
                    "quot" => Some(u32::from('"')),
                    "apos" => Some(u32::from('\'')),
                    "nbsp" => Some(u32::from(' ')),
                    _ => None,
                },
            };
            match code.and_then(char::from_u32) {
                Some(ch) => ch.to_string(),
                None => c.get(0).map_or("", |m| m.as_str()).to_string(),
            }
        }),
        None => s,
    };
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The start of an error answer, on one line.
fn excerpt(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(ERROR_BODY_CHARS) {
        Some((at, _)) => format!("{}…", text.get(..at).unwrap_or("")),
        None => text,
    }
}

/// The pages, one numbered entry each, for the model to read.
pub fn listed(found: &[Found]) -> String {
    found
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let mut entry = format!("{}. {}\n   {}", i + 1, f.title, f.url);
            if !f.snippet.is_empty() {
                entry.push_str("\n   ");
                entry.push_str(&f.snippet);
            }
            entry
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    /// A server that answers every request with `status` and `body`, and keeps each request's head.
    async fn server(status: u16, body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let heads = Arc::new(Mutex::new(Vec::new()));
        let kept = heads.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                kept.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let answer = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(answer.as_bytes()).await;
            }
        });
        (format!("http://{addr}"), heads)
    }

    #[test]
    fn a_searxng_address_is_taken_to_its_root() {
        for raw in [
            "https://s.example/",
            "https://s.example/search",
            "https://s.example/search?q=x#a",
            " https://s.example ",
        ] {
            assert_eq!(
                Engine::searxng(raw).unwrap(),
                Engine::Searxng {
                    url: "https://s.example".into()
                },
                "{raw}"
            );
        }
        assert_eq!(
            Engine::searxng("http://127.0.0.1:8888/sx/").unwrap(),
            Engine::Searxng {
                url: "http://127.0.0.1:8888/sx".into()
            }
        );
        assert!(Engine::searxng("file:///etc").is_err());
        assert!(Engine::searxng("s.example").is_err());
    }

    #[test]
    fn the_key_is_not_written_out() {
        let shown = format!("{:?}", Engine::brave(Some("sk-secret".into())));
        assert!(!shown.contains("sk-secret"), "{shown}");
    }

    #[test]
    fn markup_and_entities_are_taken_out() {
        assert_eq!(
            plain("<strong>Rust</strong> &amp; &lt;Cargo&gt; &#39;x&#x27; &nbsp;\n end &bogus;"),
            "Rust & <Cargo> 'x' end &bogus;"
        );
    }

    #[test]
    fn only_web_addresses_are_kept_and_at_most_ten() {
        let mut results: Vec<Value> = vec![
            json!({"title": "bad", "url": "javascript:alert(1)"}),
            json!({"title": "no url"}),
            json!({"url": "https://untitled.example/"}),
        ];
        for i in 0..20 {
            results.push(json!({"title": format!("t{i}"), "url": format!("https://e.example/{i}"), "content": "c"}));
        }
        let found = parse_searxng(&json!({ "results": results }));
        assert_eq!(found.len(), MOST_RESULTS);
        assert_eq!(found[0].title, "https://untitled.example/");
        assert_eq!(found[1].url, "https://e.example/0");
        assert!(parse_searxng(&json!({"results": "x"})).is_empty());
        assert!(parse_brave(&json!({})).is_empty());
    }

    #[tokio::test]
    async fn searxng_is_asked_for_json_and_its_results_are_listed() {
        let (url, heads) = server(
            200,
            r#"{"results":[{"title":"The <b>Rust</b> Book","url":"https://doc.rust-lang.org/book/","content":"Learn Rust"}]}"#,
        )
        .await;
        let engine = Engine::searxng(&format!("{url}/search")).unwrap();
        let found = search(&engine, "rust book").await.unwrap();
        assert_eq!(
            listed(&found),
            "1. The Rust Book\n   https://doc.rust-lang.org/book/\n   Learn Rust"
        );
        let head = heads.lock().unwrap()[0].clone();
        assert!(
            head.starts_with("GET /search?q=rust+book&format=json "),
            "{head}"
        );
    }

    #[tokio::test]
    async fn searxng_without_json_says_how_to_turn_it_on() {
        let (url, _) = server(403, "Forbidden").await;
        let err = search(&Engine::searxng(&url).unwrap(), "x")
            .await
            .unwrap_err();
        assert!(err.contains("search.formats"), "{err}");
        let (url, _) = server(200, "<html>results</html>").await;
        let err = search(&Engine::searxng(&url).unwrap(), "x")
            .await
            .unwrap_err();
        assert!(err.contains("search.formats"), "{err}");
    }

    #[tokio::test]
    async fn brave_gets_its_key_in_a_header_and_plain_snippets() {
        let (url, heads) = server(
            200,
            r#"{"web":{"results":[{"title":"Tokio","url":"https://tokio.rs/","description":"An <strong>async</strong> runtime"}]}}"#,
        )
        .await;
        let engine = Engine::Brave {
            key: Some("bk-1".into()),
            url: format!("{url}/res/v1/web/search"),
        };
        let found = search(&engine, "tokio").await.unwrap();
        assert_eq!(found[0].snippet, "An async runtime");
        let head = heads.lock().unwrap()[0].to_ascii_lowercase();
        assert!(head.contains("x-subscription-token: bk-1"), "{head}");
        assert!(head.contains("count=10"), "{head}");
        assert!(head.contains("text_decorations=false"), "{head}");
    }

    #[tokio::test]
    async fn brave_errors_say_what_to_do_without_the_key() {
        let missing = search(&Engine::brave(None), "x").await.unwrap_err();
        assert!(missing.contains("BRAVE_SEARCH_API_KEY"), "{missing}");
        for (status, word) in [(401, "refused the key"), (429, "limit"), (500, "HTTP 500")] {
            let (url, _) = server(status, r#"{"error":"no"}"#).await;
            let engine = Engine::Brave {
                key: Some("bk-secret".into()),
                url,
            };
            let err = search(&engine, "x").await.unwrap_err();
            assert!(err.contains(word), "{status}: {err}");
            assert!(!err.contains("bk-secret"), "{err}");
        }
    }

    #[tokio::test]
    async fn brave_does_not_follow_a_redirect_with_the_key() {
        let (url, _) = server(302, "").await;
        let engine = Engine::Brave {
            key: Some("bk-1".into()),
            url,
        };
        let err = search(&engine, "x").await.unwrap_err();
        assert!(err.contains("HTTP 302"), "{err}");
    }
}
