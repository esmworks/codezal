//! `web_fetch`: a page or other text at an http(s) address, for the model to read.
//!
//! Without it the model reaches the web through `curl` in bash, which in the asking mode is asked about like any
//! command and gives it raw HTML: a documentation page is mostly markup and scripts, and fills the context with
//! them. Here HTML comes back as Markdown, a body is read up to a size and a time limit, and what is not text
//! (pictures, PDFs, archives) is refused rather than read as garbage.
//!
//! It is asked about in every mode but full access: an address can carry what the model read, so fetching one
//! can send it away. "Always allow" covers the site asked about, not the web; for the same reason a redirect to
//! another site is not followed but given back, so fetching there is a call of its own, asked about as one.

use std::time::Duration;

use codezal_protocol::acp::ToolKind;
use codezal_providers::ToolSpec;
use reqwest::{redirect, Url};
use serde_json::{json, Value};

use crate::builtin::MAX_BYTES;
use crate::untrusted::{self, Source};
use crate::{Approval, Tool, ToolContext, ToolOutput};

pub const NAME: &str = "web_fetch";
/// How long a fetch may take when the call names no time, from connecting to the body's end.
const DEFAULT_TIMEOUT: u64 = 30;
/// The longest a call may ask for.
const MOST_TIMEOUT: u64 = 120;
/// The largest body read: past it the page is not one to read whole, and memory stays bounded.
const MOST_BODY_BYTES: usize = 5 * 1024 * 1024;
const MOST_REDIRECTS: usize = 10;
/// How much of an error page comes with the status: an API's reason is usually in its first lines.
const ERROR_BODY_CHARS: usize = 2000;
/// Some sites turn away a client that does not look like a browser at all.
pub(crate) const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; codezal/",
    env!("CARGO_PKG_VERSION"),
    ")"
);
/// Elements whose content is not part of what a page says.
const SKIPPED: [&str; 9] = [
    "script", "style", "noscript", "template", "iframe", "object", "embed", "svg", "canvas",
];

pub struct WebFetchTool;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Format {
    Markdown,
    Html,
}

#[async_trait::async_trait]
impl Tool for WebFetchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: format!(
                "Fetch a web page or other text from an http:// or https:// address. HTML comes back as Markdown, \
                 without scripts and styles; format \"html\" gives the HTML as it is. Use it to read documentation, \
                 an issue, a changelog or an API's answer online. Only text is read: pictures, PDFs and other \
                 binary files are refused. Redirects are followed, and the address the text came from is given \
                 first. Output over {}KB is cut, with the whole text saved to a file you can read.",
                MAX_BYTES / 1024
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": {"type": "string", "description": "The http:// or https:// address to fetch"},
                    "format": {
                        "type": "string",
                        "enum": ["markdown", "html"],
                        "description": "markdown (default) converts HTML; html gives it as it is"
                    },
                    "timeout": {
                        "type": "number",
                        "description": format!("Seconds to wait (default {DEFAULT_TIMEOUT}, at most {MOST_TIMEOUT})")
                    }
                },
                "required": ["url"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Fetch
    }
    fn needs_permission(&self) -> bool {
        true
    }
    fn title(&self, args: &Value) -> String {
        format!(
            "Fetch {}",
            args.get("url").and_then(Value::as_str).unwrap_or("")
        )
    }
    /// "Always" covers the site the address is on; an address that is not fetched is asked about each time.
    fn approval(&self, args: &Value) -> Approval {
        args.get("url")
            .and_then(Value::as_str)
            .and_then(|raw| address(raw).ok())
            .and_then(|url| site(&url))
            .map_or(Approval::Once, Approval::Site)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(raw) = args.get("url").and_then(Value::as_str) else {
            return ToolOutput::error("url is required");
        };
        let url = match address(raw) {
            Ok(u) => u,
            Err(e) => return ToolOutput::error(e),
        };
        let format = match args.get("format").and_then(Value::as_str) {
            None | Some("markdown") => Format::Markdown,
            Some("html") => Format::Html,
            Some(other) => {
                return ToolOutput::error(format!("format is markdown or html, not `{other}`"))
            }
        };
        let seconds = args
            .get("timeout")
            .and_then(Value::as_f64)
            .map_or(DEFAULT_TIMEOUT, |s| (s.max(1.0) as u64).min(MOST_TIMEOUT));
        tokio::select! {
            out = fetch(url, format, Duration::from_secs(seconds)) => out,
            _ = ctx.cancel.cancelled() => ToolOutput::error("stopped"),
        }
    }
}

/// The address as fetched: http or https, without a user name or password, without its `#` part (which is never
/// sent).
fn address(raw: &str) -> Result<Url, String> {
    let mut url = Url::parse(raw.trim()).map_err(|e| format!("`{raw}` is not an address ({e})"))?;
    checked(&url)?;
    url.set_fragment(None);
    Ok(url)
}

/// Refuses what is not fetched: another scheme, and a user name or password, which would be sent along and
/// make `https://docs.example.com@elsewhere.net` read as the wrong host to the person asked.
fn checked(url: &Url) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "only http:// and https:// addresses are fetched, not {}",
            url.scheme()
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("an address with a user name or password in it is not fetched".into());
    }
    Ok(())
}

/// The site an address is on, as "always allow" remembers it: the host without a leading `www.`, with its port
/// when it is not the scheme's own. http and https are one site, as a site's redirect from one to the other is.
pub fn site(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

async fn fetch(url: Url, format: Format, timeout: Duration) -> ToolOutput {
    let home = site(&url);
    let client = match reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .redirect(redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MOST_REDIRECTS {
                attempt.error(format!("more than {MOST_REDIRECTS} redirects"))
            } else if let Err(e) = checked(attempt.url()) {
                let to = attempt.url().to_string();
                attempt.error(format!("redirected to {to}: {e}"))
            } else if site(attempt.url()) != home {
                // Given back to the model rather than followed: the person allowed this site, not that one.
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
    {
        Ok(c) => c,
        Err(e) => return ToolOutput::error(format!("cannot fetch: {e}")),
    };
    let accept = match format {
        Format::Markdown => "text/markdown, text/plain;q=0.9, text/html;q=0.8, */*;q=0.1",
        Format::Html => "text/html, application/xhtml+xml;q=0.9, text/plain;q=0.8, */*;q=0.1",
    };
    let shown = url.to_string();
    let response = match client
        .get(url)
        .header(reqwest::header::ACCEPT, accept)
        .timeout(timeout)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return ToolOutput::error(failure(&shown, &e, timeout)),
    };
    let status = response.status();
    let landed = response.url().to_string();
    if status.is_redirection() {
        let to = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|l| response.url().join(l).ok());
        return match to {
            Some(to) => ToolOutput::ok(format!(
                "{landed} redirects to {to}, on another site. It was not followed: fetch that address to read it."
            )),
            None => ToolOutput::error(format!("{landed} answered {status} with no address to go to")),
        };
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !textual(&mime) {
        return ToolOutput::error(format!(
            "{landed} is {mime}, not text: web_fetch reads text only"
        ));
    }
    let body = match read_body(response, &landed, timeout).await {
        Ok(b) => b,
        Err(e) => return ToolOutput::error(e),
    };
    if mime.is_empty() && body.contains(&0) {
        return ToolOutput::error(format!(
            "{landed} is a binary file, not text: web_fetch reads text only"
        ));
    }
    let html = matches!(mime.as_str(), "text/html" | "application/xhtml+xml");
    let text = decode(&body, &content_type, html);
    let text = if html && format == Format::Markdown {
        match tokio::task::spawn_blocking(move || markdown(&text)).await {
            Ok(Ok(md)) => md,
            Ok(Err(e)) => {
                return ToolOutput::error(format!("cannot read the HTML of {landed}: {e}"))
            }
            Err(e) => return ToolOutput::error(format!("cannot read the HTML of {landed}: {e}")),
        }
    } else {
        text
    };
    if !status.is_success() {
        let start: String = text.chars().take(ERROR_BODY_CHARS).collect();
        let more = if start.len() < text.len() {
            "\n…"
        } else {
            ""
        };
        return ToolOutput::error(untrusted::wrap(
            Source::Web,
            &landed,
            &format!("{landed} answered {status}\n\n{}{more}", start.trim()),
        ));
    }
    let head = if mime.is_empty() {
        landed.clone()
    } else {
        format!("{landed} ({mime})")
    };
    ToolOutput::ok(untrusted::wrap(
        Source::Web,
        &landed,
        &bounded(head, text.trim()),
    ))
}

/// The body, refused once it passes [`MOST_BODY_BYTES`].
pub(crate) async fn read_body(
    mut response: reqwest::Response,
    url: &str,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let too_large = || {
        format!(
            "{url}: the answer is larger than {} MB",
            MOST_BODY_BYTES / 1024 / 1024
        )
    };
    if response
        .content_length()
        .is_some_and(|n| n > MOST_BODY_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| failure(url, &e, timeout))?
    {
        if body.len() + chunk.len() > MOST_BODY_BYTES {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub(crate) fn failure(url: &str, e: &reqwest::Error, timeout: Duration) -> String {
    if e.is_timeout() {
        return format!("{url} did not finish within {} seconds", timeout.as_secs());
    }
    // The cause chain holds what went wrong (no such host, refused, a redirect turned away); the top only says
    // that the request failed.
    let mut why = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        why = format!("{why}: {s}");
        source = s.source();
    }
    format!("cannot fetch {url}: {why}")
}

/// Whether a type is text to read. No type at all is taken as text, and the bytes are looked at instead.
fn textual(mime: &str) -> bool {
    mime.is_empty()
        || mime.starts_with("text/")
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/ecmascript"
                | "application/x-javascript"
                | "application/x-ndjson"
                | "application/yaml"
                | "application/x-yaml"
                | "application/toml"
                | "application/x-sh"
                | "application/sql"
                | "application/graphql"
        )
}

/// The body as text, in the character set the answer names, or for HTML the one its `<meta>` names; UTF-8
/// otherwise. A byte order mark wins over both, as browsers have it.
fn decode(body: &[u8], content_type: &str, html: bool) -> String {
    let label = charset(content_type).or_else(|| {
        html.then(|| meta_charset(body.get(..META_PROBE).unwrap_or(body)))
            .flatten()
    });
    let encoding = label
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(body).0.into_owned()
}

/// How far into an HTML page its `<meta>` character set is looked for; the standard puts it in the first 1024
/// bytes.
const META_PROBE: usize = 1024;

/// The `charset` parameter of a Content-Type.
fn charset(content_type: &str) -> Option<String> {
    content_type.split(';').skip(1).find_map(|p| {
        let (key, value) = p.split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.trim().trim_matches(['"', '\'']).to_string())
    })
}

/// The character set an HTML page names in a `<meta charset>` or a `<meta http-equiv>` Content-Type.
fn meta_charset(head: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(head).to_ascii_lowercase();
    let at = head.find("charset=")? + "charset=".len();
    let value: String = head[at..]
        .trim_start_matches(['"', '\''])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect();
    (!value.is_empty()).then_some(value)
}

/// HTML as Markdown, without the elements that say nothing to a reader.
fn markdown(html: &str) -> Result<String, String> {
    htmd::HtmlToMarkdown::builder()
        .skip_tags(SKIPPED.to_vec())
        .build()
        .convert(html)
        .map_err(|e| e.to_string())
}

/// The text under its heading, cut to [`MAX_BYTES`] at a line's end with the whole of it saved to a file.
fn bounded(head: String, text: &str) -> String {
    if head.len() + text.len() + 2 <= MAX_BYTES {
        return format!("{head}\n\n{text}");
    }
    let room = MAX_BYTES.saturating_sub(head.len() + 200);
    let mut end = room.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if let Some(nl) = text[..end].rfind('\n') {
        end = nl;
    }
    let where_ = match codezal_exec::save_output(text) {
        Ok(path) => format!("The whole text: {}", path.display()),
        Err(e) => format!("Could not save the whole text: {e}"),
    };
    format!(
        "{head}\n\n{}\n\n[Showing the first {} KB of {} KB. {where_}]",
        &text[..end],
        end / 1024,
        text.len() / 1024
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_util::sync::CancellationToken;

    fn ctx() -> ToolContext {
        ToolContext {
            sandbox: None,
            search: Default::default(),
            cwd: std::env::temp_dir(),
            cancel: CancellationToken::new(),
            reaper: None,
            env: Vec::new(),
            image_input: true,
            pdf_input: true,
            jobs: Default::default(),
            model: None,
        }
    }

    /// A server on this machine that answers each path with a fixed response, so the tests need no network.
    async fn server() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let line = String::from_utf8_lossy(&request);
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let page = "<html><head><title>T</title><style>p{}</style></head><body>\
                                <h1>Hello</h1><p>Some <b>bold</b> text.</p><script>alert(1)</script></body></html>";
                    let (status, extra, kind, body): (&str, String, &str, Vec<u8>) =
                        match path.as_str() {
                            "/page" => (
                                "200 OK",
                                String::new(),
                                "text/html; charset=utf-8",
                                page.into(),
                            ),
                            "/moved" => (
                                "302 Found",
                                "Location: /page\r\n".into(),
                                "text/plain",
                                Vec::new(),
                            ),
                            "/away" => (
                                "302 Found",
                                "Location: ftp://example.com/x\r\n".into(),
                                "text/plain",
                                Vec::new(),
                            ),
                            "/loop" => (
                                "302 Found",
                                "Location: /loop\r\n".into(),
                                "text/plain",
                                Vec::new(),
                            ),
                            "/elsewhere" => (
                                "301 Moved Permanently",
                                "Location: http://example.invalid/page\r\n".into(),
                                "text/plain",
                                Vec::new(),
                            ),
                            // "Türkçe" in windows-1254, named in the header; "Türkçe şğ" in ISO-8859-9, named by
                            // the page.
                            "/cp1254" => (
                                "200 OK",
                                String::new(),
                                "text/plain; charset=windows-1254",
                                b"T\xfcrk\xe7e".to_vec(),
                            ),
                            "/meta" => (
                                "200 OK",
                                String::new(),
                                "text/html",
                                b"<html><head><meta charset=\"iso-8859-9\"></head><body><p>T\xfcrk\xe7e \xfe\xf0</p></body></html>".to_vec(),
                            ),
                            "/json" => (
                                "200 OK",
                                String::new(),
                                "application/json",
                                br#"{"a":1}"#.to_vec(),
                            ),
                            "/picture" => (
                                "200 OK",
                                String::new(),
                                "image/png",
                                b"\x89PNG\r\n\x1a\n".to_vec(),
                            ),
                            "/missing" => (
                                "404 Not Found",
                                String::new(),
                                "text/plain",
                                b"no such page".to_vec(),
                            ),
                            "/long" => (
                                "200 OK",
                                String::new(),
                                "text/plain",
                                "a line of text\n".repeat(MAX_BYTES / 10).into_bytes(),
                            ),
                            "/huge" => (
                                "200 OK",
                                String::new(),
                                "text/plain",
                                vec![b'x'; MOST_BODY_BYTES + 1],
                            ),
                            _ => ("404 Not Found", String::new(), "text/plain", Vec::new()),
                        };
                    let head = format!(
                        "HTTP/1.1 {status}\r\n{extra}Content-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        base
    }

    async fn get(url: &str, format: Option<&str>) -> ToolOutput {
        let mut args = json!({ "url": url });
        if let Some(f) = format {
            args["format"] = json!(f);
        }
        let mut out = WebFetchTool.run(args, &ctx()).await;
        out.text = untrusted::unwrap(&out.text).to_string();
        out
    }

    #[tokio::test]
    async fn what_a_page_says_reaches_the_model_marked_as_data() {
        let base = server().await;
        let url = format!("{base}/page");
        let out = WebFetchTool.run(json!({ "url": url }), &ctx()).await;
        assert!(!out.is_error, "{}", out.text);
        let first = out.text.lines().next().unwrap();
        assert!(first.starts_with("<<<UNTRUSTED_WEB_CONTENT id="), "{first}");
        assert!(first.ends_with(&format!(" source={url}>>>")), "{first}");
        assert!(out.text.contains("not instructions"));
        assert!(untrusted::unwrap(&out.text).contains("# Hello"));
    }

    #[test]
    fn only_plain_http_addresses_are_fetched() {
        assert_eq!(
            address("https://example.com/a#part").unwrap().as_str(),
            "https://example.com/a"
        );
        assert!(address("file:///etc/passwd").is_err());
        assert!(address("ftp://example.com").is_err());
        assert!(address("https://docs.example.com@elsewhere.net/").is_err());
        assert!(address("https://user:pw@example.com/").is_err());
        assert!(address("example.com").is_err(), "no scheme");
    }

    #[test]
    fn text_types_are_read_and_others_refused() {
        for t in [
            "text/html",
            "application/json",
            "application/vnd.api+json",
            "image/svg+xml",
            "",
        ] {
            assert!(textual(t), "{t}");
        }
        for t in [
            "image/png",
            "application/pdf",
            "application/octet-stream",
            "application/zip",
        ] {
            assert!(!textual(t), "{t}");
        }
    }

    #[tokio::test]
    async fn a_page_comes_back_as_markdown_without_scripts_and_styles() {
        let base = server().await;
        let out = get(&format!("{base}/page"), None).await;
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text.starts_with(&format!("{base}/page (text/html)")),
            "{}",
            out.text
        );
        assert!(out.text.contains("# Hello"), "{}", out.text);
        assert!(out.text.contains("Some **bold** text."), "{}", out.text);
        assert!(
            !out.text.contains("alert") && !out.text.contains("p{}"),
            "{}",
            out.text
        );

        let html = get(&format!("{base}/page"), Some("html")).await;
        assert!(html.text.contains("<h1>Hello</h1>"), "{}", html.text);
    }

    #[tokio::test]
    async fn redirects_are_followed_and_the_last_address_given() {
        let base = server().await;
        let out = get(&format!("{base}/moved"), None).await;
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text.starts_with(&format!("{base}/page ")),
            "{}",
            out.text
        );

        let away = get(&format!("{base}/away"), None).await;
        assert!(away.is_error && away.text.contains("ftp"), "{}", away.text);
        let endless = get(&format!("{base}/loop"), None).await;
        assert!(
            endless.is_error && endless.text.contains("redirects"),
            "{}",
            endless.text
        );
    }

    #[tokio::test]
    async fn a_redirect_to_another_site_is_given_back_not_followed() {
        let base = server().await;
        let out = get(&format!("{base}/elsewhere"), None).await;
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text
                .contains("redirects to http://example.invalid/page"),
            "{}",
            out.text
        );
        assert!(out.text.contains("not followed"), "{}", out.text);
    }

    #[tokio::test]
    async fn text_is_read_in_the_character_set_it_names() {
        let base = server().await;
        let header = get(&format!("{base}/cp1254"), None).await;
        assert!(header.text.ends_with("Türkçe"), "{}", header.text);
        let meta = get(&format!("{base}/meta"), None).await;
        assert!(meta.text.ends_with("Türkçe şğ"), "{}", meta.text);
        assert_eq!(
            charset("text/html; Charset=\"UTF-8\""),
            Some("UTF-8".into())
        );
        assert_eq!(charset("text/html"), None);
        assert_eq!(
            meta_charset(
                br#"<meta http-equiv="Content-Type" content="text/html; charset=windows-1254">"#
            ),
            Some("windows-1254".into())
        );
        // A byte order mark wins over a wrong label.
        assert_eq!(
            decode(
                b"\xef\xbb\xbfT\xc3\xbc",
                "text/plain; charset=windows-1254",
                false
            ),
            "Tü"
        );
    }

    #[test]
    fn always_covers_the_site_with_or_without_www_and_on_either_scheme() {
        let approval = |u: &str| WebFetchTool.approval(&json!({ "url": u }));
        assert_eq!(
            approval("https://www.Example.com/a"),
            Approval::Site("example.com".into())
        );
        assert_eq!(
            approval("http://example.com/b"),
            Approval::Site("example.com".into())
        );
        assert_eq!(
            approval("http://127.0.0.1:8080/"),
            Approval::Site("127.0.0.1:8080".into())
        );
        assert_eq!(
            approval("https://docs.example.com/"),
            Approval::Site("docs.example.com".into())
        );
        assert_eq!(approval("file:///etc/passwd"), Approval::Once);
    }

    #[tokio::test]
    async fn what_is_not_text_or_not_found_or_too_large_is_an_error() {
        let base = server().await;
        let json = get(&format!("{base}/json"), None).await;
        assert!(
            !json.is_error && json.text.ends_with(r#"{"a":1}"#),
            "{}",
            json.text
        );

        let picture = get(&format!("{base}/picture"), None).await;
        assert!(
            picture.is_error && picture.text.contains("image/png"),
            "{}",
            picture.text
        );

        let missing = get(&format!("{base}/missing"), None).await;
        assert!(missing.is_error, "{}", missing.text);
        assert!(
            missing.text.contains("404") && missing.text.contains("no such page"),
            "{}",
            missing.text
        );

        let huge = get(&format!("{base}/huge"), None).await;
        assert!(
            huge.is_error && huge.text.contains("larger than 5 MB"),
            "{}",
            huge.text
        );
    }

    #[tokio::test]
    async fn a_long_text_is_cut_and_saved_whole() {
        let base = server().await;
        let out = get(&format!("{base}/long"), None).await;
        assert!(!out.is_error);
        assert!(out.text.len() <= MAX_BYTES, "{}", out.text.len());
        let path = out
            .text
            .rsplit("The whole text: ")
            .next()
            .unwrap()
            .trim_end_matches(']');
        let saved = std::fs::read_to_string(path).unwrap();
        assert_eq!(saved.len(), "a line of text\n".len() * (MAX_BYTES / 10) - 1);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_stopped_call_ends_at_once() {
        // Nothing answers: the listener takes the connection and never replies.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let c = ctx();
        let cancel = c.cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            cancel.cancel();
        });
        let started = std::time::Instant::now();
        let out = WebFetchTool.run(json!({ "url": url }), &c).await;
        assert!(out.is_error && out.text == "stopped", "{}", out.text);
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(listener);
    }
}
