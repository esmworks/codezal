//! Signing in to MCP servers over HTTP that ask for it, as MCP's authorization asks: OAuth 2.1 with PKCE, the
//! authorization server found through the server's protected resource metadata (RFC 9728) and its own metadata
//! (RFC 8414), codezal registered as a client on its own (RFC 7591), and every request naming the server it is
//! for (RFC 8707).
//!
//! The sign-in happens in `codezal mcp login`, which has a terminal and can open the browser; a session only uses
//! the kept token, and renews it when it has run out. Tokens are kept in `mcp-auth.json` in codezal's home,
//! readable by its owner alone, and are never logged or shown.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use codezal_protocol::McpServer;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const FILE: &str = "mcp-auth.json";
/// How long the person has to finish signing in, in the browser.
const SIGN_IN_TIME: Duration = Duration::from_secs(300);
/// A token this close to running out is renewed before use.
const RENEW_BEFORE: u64 = 60;
const HTTP_TIME: Duration = Duration::from_secs(30);

/// A server's kept sign-in.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Kept {
    /// The endpoint it was for; a server whose URL changed signs in again.
    url: String,
    resource: String,
    token_endpoint: String,
    client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    /// Seconds since 1970 when the access token runs out, when the server said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
}

fn read(home: &Path) -> BTreeMap<String, Kept> {
    std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn write(home: &Path, all: &BTreeMap<String, Kept>) -> Result<()> {
    let text = serde_json::to_string_pretty(all)?;
    crate::auth::write_private(home, FILE, &text)
        .with_context(|| format!("writing {}", home.join(FILE).display()))
}

fn keep(home: &Path, name: &str, kept: Kept) -> Result<()> {
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut all = read(home);
    all.insert(name.to_string(), kept);
    write(home, &all)
}

/// The servers with a sign-in kept.
pub fn signed_in(home: &Path) -> Vec<String> {
    read(home).into_keys().collect()
}

/// Forgets the sign-in to `name`; false when there was none.
pub fn logout(home: &Path, name: &str) -> Result<bool> {
    if !home.join(FILE).exists() {
        return Ok(false);
    }
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut all = read(home);
    if all.remove(name).is_none() {
        return Ok(false);
    }
    write(home, &all)?;
    Ok(true)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The URI that names the server in requests for its token: its URL without a fragment, and without the slash of
/// a bare host.
fn canonical(url: &str) -> Result<String> {
    let mut u = Url::parse(url).with_context(|| format!("`{url}` is not a URL"))?;
    u.set_fragment(None);
    let text = u.to_string();
    Ok(match text.strip_suffix('/') {
        Some(bare) if u.path() == "/" && u.query().is_none() => bare.to_string(),
        _ => text,
    })
}

fn ran_out(kept: &Kept) -> bool {
    kept.expires_at.is_some_and(|at| now() + RENEW_BEFORE >= at)
}

/// Held by the task of this process that is renewing a sign-in.
static RENEWING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The lock on `.mcp-auth.json.renew.lock` that other codezal processes take to renew a sign-in, held until the
/// file is dropped. It is apart from the one around writing the file, which is not held across a request.
async fn renewal_turn(home: &Path) -> Result<std::fs::File> {
    let path = home.join(format!(".{FILE}.renew.lock"));
    tokio::task::spawn_blocking(move || -> Result<std::fs::File> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        file.lock()
            .with_context(|| format!("cannot lock {}", path.display()))?;
        Ok(file)
    })
    .await?
}

/// The `Authorization` header to send `server` for its kept sign-in, renewed first when it has run out. `Ok(None)`
/// when the server is a program, sets its own `Authorization`, or has no sign-in kept for its URL.
pub async fn header(
    home: &Path,
    http: &reqwest::Client,
    server: &McpServer,
) -> Result<Option<String>> {
    let McpServer::Http {
        name, url, headers, ..
    } = server
    else {
        return Ok(None);
    };
    if headers
        .iter()
        .any(|h| h.name.eq_ignore_ascii_case("authorization"))
    {
        return Ok(None);
    }
    let kept_for = || read(home).remove(name).filter(|k| &k.url == url);
    let Some(kept) = kept_for() else {
        return Ok(None);
    };
    if !ran_out(&kept) {
        return Ok(Some(format!("Bearer {}", kept.access_token)));
    }
    // One renewal at a time, in this process and across codezal processes: a server that hands out a new refresh
    // token with each renewal refuses the old one after, and may take its reuse for theft and end the sign-in.
    // Whoever waited reads the sign-in again and finds it renewed.
    let _process = RENEWING.lock().await;
    let _file = renewal_turn(home).await?;
    let Some(mut kept) = kept_for() else {
        return Ok(None);
    };
    if ran_out(&kept) {
        let Some(refresh) = kept.refresh_token.clone() else {
            bail!("the sign-in has run out; sign in again with `codezal mcp login {name}`");
        };
        let mut form = vec![
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh),
            ("client_id", kept.client_id.clone()),
            ("resource", kept.resource.clone()),
        ];
        if let Some(secret) = &kept.client_secret {
            form.push(("client_secret", secret.clone()));
        }
        let got = token(http, &kept.token_endpoint, &form).await.map_err(|e| {
            anyhow!("renewing the sign-in failed ({e:#}); sign in again with `codezal mcp login {name}`")
        })?;
        kept.access_token = got.access_token;
        if got.refresh_token.is_some() {
            kept.refresh_token = got.refresh_token;
        }
        kept.expires_at = got.expires_in.map(|s| now() + s);
        keep(home, name, kept.clone())?;
    }
    Ok(Some(format!("Bearer {}", kept.access_token)))
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

/// A form body, as OAuth's token and other endpoints take it.
fn form_body(pairs: &[(&str, String)]) -> Result<String> {
    // The URL parser's query encoding is the form encoding; the address is only a carrier for it.
    let mut u = Url::parse("http://form.invalid/").context("building a form body")?;
    u.query_pairs_mut()
        .extend_pairs(pairs.iter().map(|(k, v)| (*k, v.as_str())));
    Ok(u.query().unwrap_or_default().to_string())
}

async fn token(http: &reqwest::Client, endpoint: &str, form: &[(&str, String)]) -> Result<Token> {
    let resp = http
        .post(endpoint)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept", "application/json")
        .body(form_body(form)?)
        .timeout(HTTP_TIME)
        .send()
        .await
        .with_context(|| format!("reaching {endpoint}"))?;
    let status = resp.status();
    if !status.is_success() {
        // The body may say why (`invalid_grant`); it holds no token of ours.
        let why: Value = resp.json().await.unwrap_or(Value::Null);
        bail!(
            "{endpoint} answered HTTP {status}{}",
            why.get("error")
                .and_then(Value::as_str)
                .map(|e| format!(" ({e})"))
                .unwrap_or_default()
        );
    }
    resp.json::<Token>()
        .await
        .with_context(|| format!("{endpoint} did not answer with a token"))
}

async fn get_json(http: &reqwest::Client, url: &str) -> Option<Value> {
    let resp = http
        .get(url)
        .header("accept", "application/json")
        .timeout(HTTP_TIME)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json().await.ok()
}

/// `key="value"` from a `WWW-Authenticate` header.
fn auth_param(header: &str, key: &str) -> Option<String> {
    let at = header.find(&format!("{key}="))?;
    let rest = &header[at + key.len() + 1..];
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().map(str::to_string),
        None => rest
            .split([',', ' '])
            .next()
            .map(str::to_string)
            .filter(|s| !s.is_empty()),
    }
}

/// The well-known addresses of `base`'s metadata `doc`: with the path after the well-known part, then at the root.
fn well_known(base: &str, doc: &str) -> Vec<String> {
    let Ok(u) = Url::parse(base) else {
        return vec![];
    };
    let origin = u.origin().ascii_serialization();
    let path = u.path().trim_end_matches('/');
    let mut out = Vec::new();
    if !path.is_empty() {
        out.push(format!("{origin}/.well-known/{doc}{path}"));
    }
    out.push(format!("{origin}/.well-known/{doc}"));
    out
}

/// Where to sign in: the authorization server's endpoints, the scope to ask for and the resource to name.
struct Found {
    authorization: String,
    token: String,
    registration: Option<String>,
    scope: Option<String>,
    resource: String,
}

/// Refuses authorization server metadata that names another issuer than the one it was looked up for (RFC 8414
/// section 3.3): the endpoints it gives would be another server's, and the code and verifier would go there.
fn same_issuer(meta: &Value, issuer: &str) -> Result<()> {
    let named = meta
        .get("issuer")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("the authorization server's metadata names no issuer"))?;
    if named.trim_end_matches('/') != issuer.trim_end_matches('/') {
        bail!(
            "the metadata found for the authorization server {issuer} is for another one, {named}"
        );
    }
    Ok(())
}

async fn discover(http: &reqwest::Client, url: &str) -> Result<Found> {
    // An unsigned request: a server that wants a sign-in answers 401 and says where its metadata is.
    let resp = http
        .post(url)
        .header("accept", "application/json, text/event-stream")
        .json(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": codezal_tools::mcp::PROTOCOL_VERSION, "capabilities": {},
            "clientInfo": {"name": "codezal", "version": env!("CARGO_PKG_VERSION")}}}),
        )
        .timeout(HTTP_TIME)
        .send()
        .await
        .with_context(|| format!("reaching {url}"))?;
    if resp.status().is_success() {
        bail!("the server answered without a sign-in; it does not need one");
    }
    let challenge = resp
        .headers()
        .get("www-authenticate")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let mut places: Vec<String> = auth_param(&challenge, "resource_metadata")
        .into_iter()
        .collect();
    places.extend(well_known(url, "oauth-protected-resource"));
    let mut resource_meta = None;
    for p in places {
        if let Some(v) = get_json(http, &p).await {
            resource_meta = Some(v);
            break;
        }
    }
    let canonical_url = canonical(url)?;
    // A server that publishes no metadata is taken as its own authorization server, as MCP's first authorization
    // did.
    let (issuer, resource, scopes) = match &resource_meta {
        Some(m) => (
            m.get("authorization_servers")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("the server's metadata names no authorization server"))?
                .to_string(),
            m.get("resource")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| canonical_url.clone()),
            m.get("scopes_supported")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                }),
        ),
        None => (
            Url::parse(url)?.origin().ascii_serialization(),
            canonical_url.clone(),
            None,
        ),
    };
    let scope = auth_param(&challenge, "scope")
        .or(scopes)
        .filter(|s| !s.is_empty());
    let mut places = well_known(&issuer, "oauth-authorization-server");
    places.extend(well_known(&issuer, "openid-configuration"));
    places.push(format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    ));
    let mut meta = None;
    for p in places {
        if let Some(v) = get_json(http, &p).await {
            meta = Some(v);
            break;
        }
    }
    let field = |m: &Value, k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
    let origin = Url::parse(&issuer)?.origin().ascii_serialization();
    let found = match meta {
        Some(m) => {
            same_issuer(&m, &issuer)?;
            if let Some(methods) = m
                .get("code_challenge_methods_supported")
                .and_then(Value::as_array)
            {
                if !methods.iter().any(|x| x == "S256") {
                    bail!("the authorization server does not take PKCE with S256, which signing in needs");
                }
            }
            Found {
                authorization: field(&m, "authorization_endpoint").ok_or_else(|| {
                    anyhow!("the authorization server names no authorization endpoint")
                })?,
                token: field(&m, "token_endpoint")
                    .ok_or_else(|| anyhow!("the authorization server names no token endpoint"))?,
                registration: field(&m, "registration_endpoint"),
                scope,
                resource,
            }
        }
        None => Found {
            authorization: format!("{origin}/authorize"),
            token: format!("{origin}/token"),
            registration: Some(format!("{origin}/register")),
            scope,
            resource,
        },
    };
    Ok(Found {
        authorization: checked(&found.authorization, "authorization endpoint")?,
        token: checked(&found.token, "token endpoint")?,
        registration: found
            .registration
            .map(|r| checked(&r, "registration endpoint"))
            .transpose()?,
        ..found
    })
}

/// Refuses an endpoint a server's metadata names that is not `https` (or `http` on this machine): the sign-in
/// address is opened in the browser, where another scheme (`file:`, an app's own) would start something else, and
/// tokens are not sent in the clear.
fn checked(url: &str, what: &str) -> Result<String> {
    let u = Url::parse(url).with_context(|| format!("the {what} `{url}` is not a URL"))?;
    let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    match u.scheme() {
        "https" => Ok(url.to_string()),
        "http" if local => Ok(url.to_string()),
        _ => bail!("the {what} `{url}` is not an https address; codezal does not use it"),
    }
}

fn random(bytes: usize) -> Result<String> {
    use ring::rand::SecureRandom;
    let mut buf = vec![0u8; bytes];
    ring::rand::SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| anyhow!("no random numbers to be had"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

fn challenge(verifier: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest.as_ref())
}

/// Opens `url` in the browser; false when no opener ran.
fn open_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// Waits on `listener` for the browser to come back with the authorization code for `state`.
async fn callback(listener: tokio::net::TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut sock, _) = listener.accept().await?;
        let mut buf = vec![0u8; 8192];
        let n = sock.read(&mut buf).await.unwrap_or(0);
        buf.truncate(n);
        let request = String::from_utf8_lossy(&buf).to_string();
        let target = request.split_whitespace().nth(1).unwrap_or_default();
        let Ok(u) = Url::parse(&format!("http://127.0.0.1{target}")) else {
            continue;
        };
        if u.path() != "/callback" {
            let _ = sock
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
            continue;
        }
        let q: BTreeMap<String, String> = u.query_pairs().into_owned().collect();
        // Only an answer carrying this sign-in's state counts. Anything else that reaches the port (another
        // program, an old tab) is turned away and the wait goes on, or it could end the sign-in.
        let ours = q.get("state").is_some_and(|s| s == state);
        let (status, page, result) = match (ours, q.get("code"), q.get("error")) {
            (true, _, Some(e)) => (
                "400 Bad Request",
                "The sign-in was refused. You can close this tab.",
                Some(Err(anyhow!(
                    "the sign-in was refused: {e}{}",
                    q.get("error_description")
                        .map(|d| format!(" ({d})"))
                        .unwrap_or_default()
                ))),
            ),
            (true, Some(code), None) => (
                "200 OK",
                "Codezal is signed in. You can close this tab.",
                Some(Ok(code.clone())),
            ),
            _ => (
                "400 Bad Request",
                "This answer was not for this sign-in.",
                None,
            ),
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
            page.len()
        );
        let _ = sock.write_all(reply.as_bytes()).await;
        if let Some(result) = result {
            return result;
        }
    }
}

/// Signs in to the HTTP server `name` of the config: finds where, registers codezal there, has the person sign in
/// in the browser, and keeps the token.
pub async fn login(home: &Path, config: &crate::Config, name: &str) -> Result<()> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let cwd = std::env::current_dir()?;
    let (project, _) = crate::project_mcp::servers(&cwd, home, &env);
    let server = project
        .iter()
        .chain(&config.mcp_servers)
        .find(|c| c.name() == name)
        .map(|c| c.server.clone())
        .ok_or_else(|| anyhow!("there is no MCP server `{name}`; see `codezal mcp list`"))?;
    let McpServer::Http { url, headers, .. } = &server else {
        bail!("`{name}` is a program; give it its keys in `env`");
    };
    if headers
        .iter()
        .any(|h| h.name.eq_ignore_ascii_case("authorization"))
    {
        bail!("`{name}` sends its own Authorization header; remove it to sign in instead");
    }
    let http = codezal_providers::http_client();
    let found = discover(&http, url).await?;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let redirect = format!(
        "http://127.0.0.1:{}/callback",
        listener.local_addr()?.port()
    );
    let (client_id, client_secret) = match &found.registration {
        Some(endpoint) => {
            let resp = http
                .post(endpoint)
                .json(&json!({
                    "client_name": "Codezal",
                    "redirect_uris": [redirect],
                    "grant_types": ["authorization_code", "refresh_token"],
                    "response_types": ["code"],
                    "token_endpoint_auth_method": "none",
                }))
                .timeout(HTTP_TIME)
                .send()
                .await
                .with_context(|| format!("registering codezal at {endpoint}"))?;
            if !resp.status().is_success() {
                bail!(
                    "{endpoint} did not register codezal (HTTP {})",
                    resp.status()
                );
            }
            let v: Value = resp.json().await.context("the registration answer is not JSON")?;
            (
                v.get("client_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("the registration answer has no client_id"))?
                    .to_string(),
                v.get("client_secret")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )
        }
        None => bail!(
            "the authorization server does not let codezal register itself, and codezal has no client id for it"
        ),
    };
    let verifier = random(48)?;
    let state = random(16)?;
    let mut auth = Url::parse(&found.authorization)
        .with_context(|| format!("`{}` is not a URL", found.authorization))?;
    {
        let mut q = auth.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("code_challenge", &challenge(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state)
            .append_pair("resource", &found.resource);
        if let Some(scope) = &found.scope {
            q.append_pair("scope", scope);
        }
    }
    eprintln!("Sign in to `{name}` in your browser. If it does not open, open this address:\n\n  {auth}\n");
    open_browser(auth.as_str());
    let code = tokio::time::timeout(SIGN_IN_TIME, callback(listener, &state))
        .await
        .map_err(|_| anyhow!("no sign-in within {} minutes", SIGN_IN_TIME.as_secs() / 60))??;
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", redirect),
        ("client_id", client_id.clone()),
        ("code_verifier", verifier),
        ("resource", found.resource.clone()),
    ];
    if let Some(secret) = &client_secret {
        form.push(("client_secret", secret.clone()));
    }
    let got = token(&http, &found.token, &form).await?;
    keep(
        home,
        name,
        Kept {
            url: url.clone(),
            resource: found.resource,
            token_endpoint: found.token,
            client_id,
            client_secret,
            access_token: got.access_token,
            refresh_token: got.refresh_token,
            expires_at: got.expires_in.map(|s| now() + s),
        },
    )?;
    println!("Signed in to `{name}`; new sessions use it.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_is_named_by_its_canonical_uri() {
        assert_eq!(
            canonical("https://H.example/mcp#x").unwrap(),
            "https://h.example/mcp"
        );
        assert_eq!(
            canonical("https://h.example/").unwrap(),
            "https://h.example"
        );
        assert_eq!(
            canonical("https://h.example/mcp/").unwrap(),
            "https://h.example/mcp/"
        );
    }

    #[test]
    fn metadata_is_looked_for_where_the_rfcs_put_it() {
        assert_eq!(
            well_known("https://a.example/tenant1", "oauth-authorization-server"),
            [
                "https://a.example/.well-known/oauth-authorization-server/tenant1",
                "https://a.example/.well-known/oauth-authorization-server"
            ]
        );
        assert_eq!(
            well_known("https://a.example", "oauth-protected-resource"),
            ["https://a.example/.well-known/oauth-protected-resource"]
        );
    }

    #[test]
    fn a_challenge_gives_its_parameters() {
        let h = r#"Bearer error="invalid_token", resource_metadata="https://m/.well-known/x", scope="read write""#;
        assert_eq!(
            auth_param(h, "resource_metadata").unwrap(),
            "https://m/.well-known/x"
        );
        assert_eq!(auth_param(h, "scope").unwrap(), "read write");
        assert_eq!(auth_param("Bearer realm=x", "realm").unwrap(), "x");
        assert!(auth_param(h, "nope").is_none());
    }

    #[test]
    fn pkce_follows_rfc_7636() {
        // The example of RFC 7636, appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let a = random(48).unwrap();
        assert_eq!(a.len(), 64);
        assert_ne!(a, random(48).unwrap());
    }

    #[test]
    fn only_https_endpoints_are_used() {
        assert!(checked("https://a.example/authorize", "x").is_ok());
        assert!(checked("http://127.0.0.1:8080/token", "x").is_ok());
        assert!(checked("http://localhost/token", "x").is_ok());
        for bad in [
            "http://a.example/authorize",
            "file:///Applications/Calculator.app",
            "x-app://open",
            "javascript:alert(1)",
            "http://127.0.0.1.evil.example/",
        ] {
            assert!(checked(bad, "x").is_err(), "{bad}");
        }
    }

    #[test]
    fn a_form_is_encoded() {
        assert_eq!(
            form_body(&[("a", "x y".into()), ("b", "&=".into())]).unwrap(),
            "a=x+y&b=%26%3D"
        );
    }

    #[test]
    fn metadata_is_taken_only_from_the_issuer_it_names() {
        let meta = |issuer: &str| json!({ "issuer": issuer });
        assert!(same_issuer(&meta("https://a.example/auth"), "https://a.example/auth").is_ok());
        assert!(same_issuer(&meta("https://a.example/"), "https://a.example").is_ok());
        let other = same_issuer(&meta("https://b.example"), "https://a.example").unwrap_err();
        assert!(other.to_string().contains("another one"), "{other}");
        assert!(same_issuer(&json!({}), "https://a.example").is_err());
    }

    #[tokio::test]
    async fn only_the_answer_for_this_sign_in_ends_the_wait() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let wait = tokio::spawn(async move { callback(listener, "s1").await });
        for target in [
            "/callback?code=evil&state=other",
            "/callback?error=access_denied",
            "/callback?code=c1&state=s1",
        ] {
            let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
            conn.write_all(format!("GET {target} HTTP/1.1\r\nhost: x\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut reply = String::new();
            let _ = conn.read_to_string(&mut reply).await;
        }
        assert_eq!(wait.await.unwrap().unwrap(), "c1");
    }

    /// A token endpoint that renews `r1` once, handing out `r2` with it, and refuses every other renewal.
    async fn rotating_token_endpoint() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        tokio::spawn(async move {
            let mut spent = false;
            loop {
                let Ok((mut conn, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // The head, then the body its content-length gives.
                let body = loop {
                    let n = conn.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break String::new();
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len: usize = text[..end]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap())
                            })
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + len {
                            break text[end + 4..end + 4 + len].to_string();
                        }
                    }
                };
                count.fetch_add(1, Ordering::SeqCst);
                let (status, reply) = if body.contains("refresh_token=r1") && !spent {
                    spent = true;
                    (
                        "200 OK",
                        r#"{"access_token":"a2","refresh_token":"r2","expires_in":3600}"#,
                    )
                } else {
                    ("400 Bad Request", r#"{"error":"invalid_grant"}"#)
                };
                let _ = conn
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                            reply.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            }
        });
        (format!("http://{addr}/token"), asked)
    }

    #[tokio::test]
    async fn a_sign_in_that_ran_out_is_renewed_once_when_two_ask_together() {
        let home = tempfile::tempdir().unwrap();
        let (endpoint, asked) = rotating_token_endpoint().await;
        keep(
            home.path(),
            "kb",
            Kept {
                url: "https://kb.example/mcp".into(),
                resource: "https://kb.example/mcp".into(),
                token_endpoint: endpoint,
                client_id: "c".into(),
                access_token: "a1".into(),
                refresh_token: Some("r1".into()),
                expires_at: Some(1),
                ..Kept::default()
            },
        )
        .unwrap();
        let server = McpServer::Http {
            kind: "http".into(),
            name: "kb".into(),
            url: "https://kb.example/mcp".into(),
            headers: vec![],
        };
        let http = reqwest::Client::new();
        let (a, b) = tokio::join!(
            header(home.path(), &http, &server),
            header(home.path(), &http, &server)
        );
        assert_eq!(a.unwrap().as_deref(), Some("Bearer a2"));
        assert_eq!(b.unwrap().as_deref(), Some("Bearer a2"));
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(read(home.path())["kb"].refresh_token.as_deref(), Some("r2"));
    }
}
