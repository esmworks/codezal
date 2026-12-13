//! Signing in to MCP servers over HTTP that ask for it, as MCP's authorization asks: OAuth 2.1 with PKCE, the
//! authorization server found through the server's protected resource metadata (RFC 9728) and its own metadata
//! (RFC 8414), codezal registered as a client on its own (RFC 7591), or the person's own OAuth app where the server
//! does not allow that (`mcp_clients`), and every request naming the server it is for (RFC 8707).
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
    /// Whether the token endpoint takes the secret in an `Authorization: Basic` header, not in the form.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    basic: bool,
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
        let form = vec![
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh),
            ("client_id", kept.client_id.clone()),
            ("resource", kept.resource.clone()),
        ];
        let got = token(
            http,
            &kept.token_endpoint,
            form,
            secret_of(&kept.client_id, kept.client_secret.as_deref(), kept.basic),
        )
        .await
        .map_err(|e| {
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

/// How a token request carries the client's secret.
enum Secret<'a> {
    None,
    /// In the form, as `client_secret`.
    Form(&'a str),
    /// In an `Authorization: Basic` header, with the client id (RFC 6749 section 2.3.1).
    Basic(&'a str, &'a str),
}

fn secret_of<'a>(id: &'a str, secret: Option<&'a str>, basic: bool) -> Secret<'a> {
    match secret {
        None => Secret::None,
        Some(s) if basic => Secret::Basic(id, s),
        Some(s) => Secret::Form(s),
    }
}

/// Whether a server whose metadata lists `methods` wants the secret in a header: only when it does not take it in
/// the form, which is what servers that list nothing take.
fn wants_basic(methods: Option<&[String]>) -> bool {
    methods.is_some_and(|m| {
        !m.iter().any(|x| x == "client_secret_post") && m.iter().any(|x| x == "client_secret_basic")
    })
}

async fn token(
    http: &reqwest::Client,
    endpoint: &str,
    mut form: Vec<(&str, String)>,
    secret: Secret<'_>,
) -> Result<Token> {
    let mut req = http
        .post(endpoint)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept", "application/json");
    match secret {
        Secret::None => {}
        Secret::Form(s) => form.push(("client_secret", s.to_string())),
        Secret::Basic(id, s) => {
            // Both halves are form-encoded first, as the RFC asks.
            let enc = |v: &str| {
                form_body(&[("x", v.to_string())]).map(|b| b.trim_start_matches("x=").to_string())
            };
            let pair = format!("{}:{}", enc(id)?, enc(s)?);
            req = req.header(
                "authorization",
                format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(pair)
                ),
            );
        }
    }
    let resp = req
        .body(form_body(&form)?)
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
    /// How the token endpoint takes a client's secret, when its metadata says.
    auth_methods: Option<Vec<String>>,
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
    // A server may answer this without a sign-in and want one only for its tools (Google's do); its metadata says
    // so, and only a server without any needs none.
    let answered = resp.status().is_success();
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
    if answered && resource_meta.is_none() {
        bail!("the server answered without a sign-in; it does not need one");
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
                auth_methods: m
                    .get("token_endpoint_auth_methods_supported")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    }),
            }
        }
        None => Found {
            authorization: format!("{origin}/authorize"),
            token: format!("{origin}/token"),
            registration: Some(format!("{origin}/register")),
            scope,
            resource,
            auth_methods: None,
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
/// Waits on the address's port on the IPv4 loopback and, for `localhost`, on the IPv6 one too, which a browser
/// may try first for that name.
async fn callback(
    v4: tokio::net::TcpListener,
    v6: Option<tokio::net::TcpListener>,
    state: &str,
) -> Result<String> {
    loop {
        let (mut sock, _) = match &v6 {
            Some(v6) => tokio::select! {
                r = v4.accept() => r?,
                r = v6.accept() => r?,
            },
            None => v4.accept().await?,
        };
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

/// Registers codezal at the server's registration `endpoint` (RFC 7591) as a client that comes back to `redirect`:
/// its id, and its secret if it was given one.
async fn register(
    http: &reqwest::Client,
    endpoint: &str,
    redirect: &str,
) -> Result<(String, Option<String>)> {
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
    let v: Value = resp
        .json()
        .await
        .context("the registration answer is not JSON")?;
    Ok((
        v.get("client_id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("the registration answer has no client_id"))?
            .to_string(),
        v.get("client_secret")
            .and_then(Value::as_str)
            .map(str::to_string),
    ))
}

/// The address the browser is sent to, to sign in.
fn authorize_url(
    found: &Found,
    client_id: &str,
    redirect: &str,
    scope: Option<&str>,
    verifier: &str,
    state: &str,
) -> Result<Url> {
    let mut auth = Url::parse(&found.authorization)
        .with_context(|| format!("`{}` is not a URL", found.authorization))?;
    {
        let mut q = auth.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", redirect)
            .append_pair("code_challenge", &challenge(verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", state)
            .append_pair("resource", &found.resource);
        if let Some(scope) = scope {
            q.append_pair("scope", scope);
        }
    }
    Ok(auth)
}

/// How codezal comes to be a client of the server's authorization server.
#[derive(Debug, PartialEq)]
enum Way<'a> {
    /// With the person's own app, which wins where the server would also register codezal.
    Own(&'a crate::mcp_clients::Client),
    /// By registering itself at this endpoint.
    Register(&'a str),
}

fn way<'a>(
    own: Option<&'a crate::mcp_clients::Client>,
    found: &'a Found,
    name: &str,
) -> Result<Way<'a>> {
    match (own, &found.registration) {
        (Some(app), _) => Ok(Way::Own(app)),
        (None, Some(endpoint)) => Ok(Way::Register(endpoint)),
        (None, None) => bail!(
            "the authorization server does not let codezal register itself. Make an OAuth app of yours there with \
             the redirect address {}, then run `codezal mcp login {name} --client-id <its id>`",
            crate::mcp_clients::Client::default().redirect()
        ),
    }
}

/// Signs in to the HTTP server `name` of the config: finds where, registers codezal there or takes the person's own
/// app (`app`, kept for the server from now on, or the one kept for it before), has the person sign in in the
/// browser, and keeps the token.
pub async fn login(
    home: &Path,
    config: &crate::Config,
    name: &str,
    app: Option<crate::mcp_clients::Client>,
) -> Result<()> {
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
    let own = match app {
        Some(mut app) => {
            app.url = Some(url.clone());
            let app = app.checked()?;
            crate::mcp_clients::set(home, name, app.clone())?;
            eprintln!(
                "Signing in with your OAuth app; it must be registered with the redirect address {}",
                app.redirect()
            );
            Some(app)
        }
        None => crate::mcp_clients::get_for(home, name, url),
    };
    let http = codezal_providers::http_client();
    let found = discover(&http, url).await?;

    // An app of the person's own is registered with one address, so the port is that one; codezal registering
    // itself takes any free port.
    let (v4, v6, redirect) = match &own {
        Some(app) => {
            let port = app.port();
            let v4 = tokio::net::TcpListener::bind(("127.0.0.1", port))
                .await
                .with_context(|| {
                    format!(
                        "port {port}, which the app's address {} names, is taken; close what holds it, or give \
                         the app another port and sign in with --port",
                        app.redirect()
                    )
                })?;
            let v6 = if app.host() == "localhost" {
                tokio::net::TcpListener::bind(("::1", port)).await.ok()
            } else {
                None
            };
            (v4, v6, app.redirect())
        }
        None => {
            let v4 = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let redirect = format!("http://127.0.0.1:{}/callback", v4.local_addr()?.port());
            (v4, None, redirect)
        }
    };
    let (client_id, client_secret, basic) = match way(own.as_ref(), &found, name)? {
        Way::Own(app) => (
            app.client_id.clone(),
            app.client_secret.clone(),
            wants_basic(found.auth_methods.as_deref()),
        ),
        Way::Register(endpoint) => {
            let (id, secret) = register(&http, endpoint, &redirect).await?;
            (id, secret, false)
        }
    };
    let scope = own
        .as_ref()
        .and_then(|a| a.scope.clone())
        .or_else(|| found.scope.clone());
    let verifier = random(48)?;
    let state = random(16)?;
    let auth = authorize_url(
        &found,
        &client_id,
        &redirect,
        scope.as_deref(),
        &verifier,
        &state,
    )?;
    eprintln!("Sign in to `{name}` in your browser. If it does not open, open this address:\n\n  {auth}\n");
    open_browser(auth.as_str());
    let code = tokio::time::timeout(SIGN_IN_TIME, callback(v4, v6, &state))
        .await
        .map_err(|_| anyhow!("no sign-in within {} minutes", SIGN_IN_TIME.as_secs() / 60))??;
    let form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", redirect),
        ("client_id", client_id.clone()),
        ("code_verifier", verifier),
        ("resource", found.resource.clone()),
    ];
    let got = token(
        &http,
        &found.token,
        form,
        secret_of(&client_id, client_secret.as_deref(), basic),
    )
    .await?;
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
            basic,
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
        let wait = tokio::spawn(async move { callback(listener, None, "s1").await });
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

    #[test]
    fn the_secret_goes_in_a_header_only_where_the_form_is_not_taken() {
        let m = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!wants_basic(None));
        assert!(!wants_basic(Some(&m(&[
            "client_secret_post",
            "client_secret_basic"
        ]))));
        assert!(wants_basic(Some(&m(&["none", "client_secret_basic"]))));
        assert!(!wants_basic(Some(&m(&["none"]))));
    }

    /// A token endpoint that answers one request with a token and hands back what it was sent.
    async fn recording_token_endpoint() -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap();
            let body = r#"{"access_token":"t"}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&buf[..n]).to_lowercase()
        });
        (format!("http://{addr}/token"), seen)
    }

    #[tokio::test]
    async fn a_secret_is_sent_where_the_endpoint_takes_it() {
        let http = reqwest::Client::new();
        let form = || vec![("grant_type", "authorization_code".to_string())];
        let (endpoint, seen) = recording_token_endpoint().await;
        token(
            &http,
            &endpoint,
            form(),
            secret_of("my id", Some("s3cret"), true),
        )
        .await
        .unwrap();
        let sent = seen.await.unwrap();
        // base64 of "my+id:s3cret", the halves form-encoded.
        let basic = base64::engine::general_purpose::STANDARD.encode("my+id:s3cret");
        assert!(
            sent.contains(&format!("authorization: basic {}", basic.to_lowercase())),
            "{sent}"
        );
        assert!(!sent.contains("client_secret"), "{sent}");
        let (endpoint, seen) = recording_token_endpoint().await;
        token(
            &http,
            &endpoint,
            form(),
            secret_of("id", Some("s3cret"), false),
        )
        .await
        .unwrap();
        let sent = seen.await.unwrap();
        assert!(
            sent.contains("client_secret=s3cret") && !sent.contains("authorization: basic"),
            "{sent}"
        );
    }

    #[test]
    fn an_own_app_signs_in_with_its_id_address_and_scope() {
        let found = Found {
            authorization: "https://accounts.example/auth".into(),
            token: "https://accounts.example/token".into(),
            registration: None,
            scope: Some("everything".into()),
            resource: "https://mail.example/mcp".into(),
            auth_methods: None,
        };
        let app = crate::mcp_clients::Client {
            client_id: "app".into(),
            scope: Some("mail.read".into()),
            host: Some("localhost".into()),
            ..Default::default()
        };
        let url = authorize_url(
            &found,
            &app.client_id,
            &app.redirect(),
            app.scope.as_deref(),
            "v",
            "s",
        )
        .unwrap();
        let q: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], "app");
        assert_eq!(
            q["redirect_uri"],
            format!(
                "http://localhost:{}/callback",
                codezal_protocol::MCP_CALLBACK_PORT
            )
        );
        assert_eq!(q["scope"], "mail.read");
        assert_eq!(q["resource"], "https://mail.example/mcp");
    }

    #[test]
    fn an_own_app_wins_over_registering_and_none_of_either_says_what_to_do() {
        let found = |registration: Option<&str>| Found {
            authorization: "https://a.example/auth".into(),
            token: "https://a.example/token".into(),
            registration: registration.map(str::to_string),
            scope: None,
            resource: "https://s.example/mcp".into(),
            auth_methods: None,
        };
        let app = crate::mcp_clients::Client {
            client_id: "mine".into(),
            ..Default::default()
        };
        let open = found(Some("https://a.example/register"));
        assert_eq!(way(Some(&app), &open, "s").unwrap(), Way::Own(&app));
        assert_eq!(
            way(None, &open, "s").unwrap(),
            Way::Register("https://a.example/register")
        );
        let closed = found(None);
        assert_eq!(way(Some(&app), &closed, "s").unwrap(), Way::Own(&app));
        let why = way(None, &closed, "s").unwrap_err().to_string();
        assert!(
            why.contains("--client-id") && why.contains("/callback"),
            "{why}"
        );
    }

    /// A server on this computer that answers MCP's `initialize` without a sign-in, as Google's do, and publishes
    /// its metadata, or none.
    async fn open_server(metadata: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let me = base.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = request.lines().next().unwrap_or_default().to_string();
                let body = if line.starts_with("POST /mcp") {
                    Some(json!({"jsonrpc": "2.0", "id": 0, "result": {}}))
                } else if !metadata {
                    None
                } else if line.contains("/.well-known/oauth-protected-resource") {
                    Some(
                        json!({"resource": format!("{me}/mcp"), "authorization_servers": [me.clone()]}),
                    )
                } else if line.contains("/.well-known/oauth-authorization-server") {
                    Some(
                        json!({"issuer": me.clone(), "authorization_endpoint": format!("{me}/auth"),
                        "token_endpoint": format!("{me}/token"),
                        "token_endpoint_auth_methods_supported": ["client_secret_basic"]}),
                    )
                } else {
                    None
                };
                let reply = match body {
                    Some(b) => {
                        let b = b.to_string();
                        format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}", b.len())
                    }
                    None => {
                        "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            .to_string()
                    }
                };
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        base
    }

    #[tokio::test]
    async fn a_server_that_answers_unsigned_is_signed_in_to_when_its_metadata_says_so() {
        let http = reqwest::Client::new();
        let base = open_server(true).await;
        let found = discover(&http, &format!("{base}/mcp")).await.unwrap();
        assert_eq!(found.token, format!("{base}/token"));
        assert_eq!(found.registration, None);
        assert!(wants_basic(found.auth_methods.as_deref()));
        let base = open_server(false).await;
        let why = discover(&http, &format!("{base}/mcp"))
            .await
            .err()
            .unwrap()
            .to_string();
        assert!(why.contains("does not need one"), "{why}");
    }
}
