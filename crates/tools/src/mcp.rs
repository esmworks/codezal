//! MCP client for the servers a client names in `session/new` (stdio and streamable HTTP).
//!
//! Server tools are offered to the model as `mcp__<server>__<tool>`. Headers for HTTP servers often carry
//! credentials; they live only in this connection and are never logged or stored.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use codezal_exec::Reaper;
use codezal_protocol::acp::{McpServer, ToolKind};
use codezal_providers::ToolSpec;
use futures::StreamExt;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex};

use crate::{Tool, ToolContext, ToolOutput};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const CALL_TIMEOUT: Duration = Duration::from_secs(600);

type Pending = Arc<StdMutex<HashMap<i64, oneshot::Sender<Result<Value>>>>>;

struct StdioConn {
    stdin: Arc<Mutex<ChildStdin>>,
    child: Mutex<Option<Child>>,
    group: codezal_exec::ProcessGroup,
    pending: Pending,
}

struct HttpConn {
    http: reqwest::Client,
    url: String,
    headers: Vec<(String, String)>,
    session_id: StdMutex<Option<String>>,
}

enum Transport {
    Stdio(Box<StdioConn>),
    Http(HttpConn),
}

pub struct Connection {
    pub name: String,
    transport: Transport,
    next_id: AtomicI64,
    reaper: Option<Arc<Reaper>>,
}

#[derive(Debug, Clone)]
pub struct McpToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

impl Connection {
    pub async fn connect(
        server: &McpServer,
        cwd: &Path,
        base_env: &[(String, String)],
        reaper: Option<Arc<Reaper>>,
        http: reqwest::Client,
    ) -> Result<Arc<Connection>> {
        let transport = match server {
            McpServer::Stdio {
                command,
                args,
                env,
                cwd: server_cwd,
                ..
            } => {
                let dir = match server_cwd {
                    Some(d) => cwd.join(d),
                    None => cwd.to_path_buf(),
                };
                // The server's own variables after the base ones, so they win, also when finding the program.
                let child_env: Vec<(String, String)> = base_env
                    .iter()
                    .cloned()
                    .chain(env.iter().map(|e| (e.name.clone(), e.value.clone())))
                    .collect();
                let mut cmd = Command::new(codezal_exec::program(command, &child_env));
                cmd.args(args)
                    .current_dir(&dir)
                    .env_clear()
                    .envs(child_env.iter().cloned())
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true);
                // Its own group lets the server and anything it starts be stopped together, also if codezal dies.
                codezal_exec::ProcessGroup::prepare(&mut cmd);
                let mut child = cmd
                    .spawn()
                    .with_context(|| format!("starting MCP server `{command}`"))?;
                let group = codezal_exec::ProcessGroup::attach(&child);
                if let Some(r) = &reaper {
                    r.register(group.id());
                }
                let stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
                let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
                let pending: Pending = Arc::new(StdMutex::new(HashMap::new()));
                let conn = StdioConn {
                    stdin: Arc::new(Mutex::new(stdin)),
                    child: Mutex::new(Some(child)),
                    group,
                    pending: pending.clone(),
                };
                spawn_reader(stdout, pending, conn.stdin.clone());
                Transport::Stdio(Box::new(conn))
            }
            McpServer::Http {
                url, headers, kind, ..
            } => {
                if kind != "http" {
                    bail!("MCP transport `{kind}` is not supported; use http or stdio");
                }
                Transport::Http(HttpConn {
                    http,
                    url: url.clone(),
                    headers: headers
                        .iter()
                        .map(|h| (h.name.clone(), h.value.clone()))
                        .collect(),
                    session_id: StdMutex::new(None),
                })
            }
        };
        let conn = Arc::new(Connection {
            name: server.name().to_string(),
            transport,
            next_id: AtomicI64::new(1),
            reaper,
        });
        let init = conn
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "codezal", "version": env!("CARGO_PKG_VERSION")}
                }),
                REQUEST_TIMEOUT,
            )
            .await
            .with_context(|| format!("initialising MCP server `{}`", conn.name));
        if let Err(e) = init {
            conn.close().await;
            return Err(e);
        }
        conn.notify("notifications/initialized", json!({})).await?;
        Ok(conn)
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        match &self.transport {
            Transport::Stdio(c) => write_line(&c.stdin, &msg).await,
            Transport::Http(c) => {
                let resp = c.post(&msg).await?;
                if !resp.status().is_success() && resp.status().as_u16() != 202 {
                    bail!("MCP server answered HTTP {}", resp.status());
                }
                Ok(())
            }
        }
    }

    pub async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        match &self.transport {
            Transport::Stdio(c) => {
                let (tx, rx) = oneshot::channel();
                c.pending
                    .lock()
                    .map_err(|_| anyhow!("lock poisoned"))?
                    .insert(id, tx);
                if let Err(e) = write_line(&c.stdin, &msg).await {
                    c.pending.lock().ok().map(|mut p| p.remove(&id));
                    return Err(e);
                }
                match tokio::time::timeout(timeout, rx).await {
                    Ok(Ok(r)) => r,
                    Ok(Err(_)) => bail!("MCP server `{}` exited", self.name),
                    Err(_) => {
                        c.pending.lock().ok().map(|mut p| p.remove(&id));
                        bail!("MCP server `{}` did not answer {method} in time", self.name)
                    }
                }
            }
            Transport::Http(c) => tokio::time::timeout(timeout, c.request(id, &msg))
                .await
                .map_err(|_| {
                    anyhow!("MCP server `{}` did not answer {method} in time", self.name)
                })?,
        }
    }

    pub async fn list_tools(&self) -> Result<Vec<McpToolDef>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..50 {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let r = self.request("tools/list", params, REQUEST_TIMEOUT).await?;
            for t in r
                .get("tools")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let Some(name) = t.get("name").and_then(Value::as_str) else {
                    continue;
                };
                out.push(McpToolDef {
                    name: name.into(),
                    description: t
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .into(),
                    input_schema: t
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object"})),
                });
            }
            cursor = r
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    pub async fn call_tool(&self, name: &str, args: Value) -> ToolOutput {
        match self
            .request(
                "tools/call",
                json!({"name": name, "arguments": args}),
                CALL_TIMEOUT,
            )
            .await
        {
            Err(e) => ToolOutput::error(format!("{e:#}")),
            Ok(r) => {
                let mut text = String::new();
                for c in r
                    .get("content")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                {
                    match c.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            text.push_str(c.get("text").and_then(Value::as_str).unwrap_or_default())
                        }
                        Some("resource") => {
                            let res = &c["resource"];
                            text.push_str(res.get("text").and_then(Value::as_str).unwrap_or_else(
                                || {
                                    res.get("uri")
                                        .and_then(Value::as_str)
                                        .unwrap_or("[resource]")
                                },
                            ))
                        }
                        Some(other) => text.push_str(&format!("[{other} content]")),
                        None => {}
                    }
                    text.push('\n');
                }
                if text.trim().is_empty() {
                    if let Some(s) = r.get("structuredContent") {
                        text = s.to_string();
                    }
                }
                let is_error = r.get("isError").and_then(Value::as_bool).unwrap_or(false);
                ToolOutput {
                    text: text.trim_end().to_string(),
                    is_error,
                    ..Default::default()
                }
            }
        }
    }

    /// Stops a stdio server (its whole process group) or ends an HTTP session.
    pub async fn close(&self) {
        match &self.transport {
            Transport::Stdio(c) => {
                if let Some(mut child) = c.child.lock().await.take() {
                    c.group.terminate();
                    if tokio::time::timeout(Duration::from_secs(2), child.wait())
                        .await
                        .is_err()
                    {
                        c.group.kill();
                        let _ = child.wait().await;
                    }
                }
                if let Some(r) = &self.reaper {
                    r.unregister(c.group.id());
                }
            }
            Transport::Http(c) => {
                let sid = c.session_id.lock().ok().and_then(|s| s.clone());
                if let Some(sid) = sid {
                    let mut req = c.http.delete(&c.url).header("Mcp-Session-Id", sid);
                    for (k, v) in &c.headers {
                        req = req.header(k.as_str(), v.as_str());
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(5), req.send()).await;
                }
            }
        }
    }
}

async fn write_line(stdin: &Mutex<ChildStdin>, msg: &Value) -> Result<()> {
    let mut line = msg.to_string();
    line.push('\n');
    let mut w = stdin.lock().await;
    w.write_all(line.as_bytes()).await?;
    w.flush().await?;
    Ok(())
}

fn spawn_reader(
    stdout: tokio::process::ChildStdout,
    pending: Pending,
    stdin: Arc<Mutex<ChildStdin>>,
) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            // Requests from the server: ping is answered, anything else (roots, sampling) is declined, so a
            // server that waits for an answer is not left hanging.
            if let Some(method) = v.get("method").and_then(Value::as_str) {
                if let Some(id) = v.get("id") {
                    let reply = if method == "ping" {
                        json!({"jsonrpc": "2.0", "id": id, "result": {}})
                    } else {
                        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method not found: {method}")}})
                    };
                    let _ = write_line(&stdin, &reply).await;
                }
                continue;
            }
            let Some(id) = v.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let tx = pending.lock().ok().and_then(|mut p| p.remove(&id));
            if let Some(tx) = tx {
                let _ = tx.send(rpc_result(&v));
            }
        }
        // The server exited: every waiting request fails.
        if let Ok(mut p) = pending.lock() {
            p.clear();
        }
    });
}

fn rpc_result(v: &Value) -> Result<Value> {
    if let Some(e) = v.get("error") {
        bail!(
            "MCP error {}: {}",
            e.get("code").and_then(Value::as_i64).unwrap_or(0),
            e.get("message").and_then(Value::as_str).unwrap_or("")
        );
    }
    Ok(v.get("result").cloned().unwrap_or(Value::Null))
}

impl HttpConn {
    async fn post(&self, msg: &Value) -> Result<reqwest::Response> {
        let mut req = self
            .http
            .post(&self.url)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", PROTOCOL_VERSION)
            .json(msg);
        for (k, v) in &self.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(sid) = self.session_id.lock().ok().and_then(|s| s.clone()) {
            req = req.header("Mcp-Session-Id", sid);
        }
        let resp = req.send().await.context("MCP request failed")?;
        if let Some(sid) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            if let Ok(mut s) = self.session_id.lock() {
                *s = Some(sid.to_string());
            }
        }
        Ok(resp)
    }

    async fn request(&self, id: i64, msg: &Value) -> Result<Value> {
        let resp = self.post(msg).await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("MCP server answered HTTP {status}");
        }
        let is_sse = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("text/event-stream"));
        if !is_sse {
            let v: Value = resp.json().await.context("MCP response is not JSON")?;
            return rpc_result(&v);
        }
        let mut parser = codezal_providers::sse::SseParser::default();
        let mut body = resp.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.context("MCP stream failed")?;
            for ev in parser.push(&chunk) {
                if let Ok(v) = serde_json::from_str::<Value>(&ev.data) {
                    if v.get("id").and_then(Value::as_i64) == Some(id) && v.get("method").is_none()
                    {
                        return rpc_result(&v);
                    }
                }
            }
        }
        bail!("MCP stream ended without a response")
    }
}

/// Model-facing tool name: `mcp__<server>__<tool>`, limited to the characters and length providers accept.
pub fn tool_name(server: &str, tool: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let mut n = format!("mcp__{}__{}", clean(server), clean(tool));
    n.truncate(64);
    n
}

pub struct McpTool {
    conn: Arc<Connection>,
    def: McpToolDef,
    name: String,
}

impl McpTool {
    pub fn new(conn: Arc<Connection>, def: McpToolDef) -> McpTool {
        let name = tool_name(&conn.name, &def.name);
        McpTool { conn, def, name }
    }
}

#[async_trait::async_trait]
impl Tool for McpTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name.clone(),
            description: self.def.description.clone(),
            parameters: self.def.input_schema.clone(),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Other
    }
    fn needs_permission(&self) -> bool {
        true
    }
    fn title(&self, _args: &Value) -> String {
        format!("{}: {}", self.conn.name, self.def.name)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        tokio::select! {
            out = self.conn.call_tool(&self.def.name, args) => out,
            _ = ctx.cancel.cancelled() => ToolOutput::error("cancelled by the user"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sanitised() {
        assert_eq!(tool_name("my server", "do.it"), "mcp__my_server__do_it");
        assert!(tool_name("s", &"x".repeat(100)).len() <= 64);
    }

    /// Writes a tiny stdio MCP server in Python that answers initialize, tools/list and tools/call.
    fn write_stdio_server(dir: &Path) -> std::path::PathBuf {
        let script = dir.join("srv.py");
        std::fs::write(
            &script,
            r#"
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    meth = m["method"]
    if meth == "initialize": r = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "t", "version": "1"}}
    elif meth == "tools/list": r = {"tools": [{"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}}]}
    elif meth == "tools/call": r = {"content": [{"type": "text", "text": "got " + json.dumps(m["params"]["arguments"])}]}
    else: r = {}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#,
        )
        .unwrap();
        script
    }

    async fn stdio_round_trip(server: &McpServer, dir: &Path) {
        // As the agent gives it: Python on Windows does not start without variables such as SystemRoot.
        let env = codezal_exec::scrubbed_env();
        let conn = Connection::connect(server, dir, &env, None, reqwest::Client::new())
            .await
            .unwrap();
        let tools = conn.list_tools().await.unwrap();
        assert_eq!(tools[0].name, "echo");
        let out = conn.call_tool("echo", json!({"a": 1})).await;
        assert_eq!(out.text, "got {\"a\": 1}");
        conn.close().await;
    }

    #[tokio::test]
    async fn stdio_server_round_trip() {
        let Some(python) = python() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let script = write_stdio_server(tmp.path());
        let server = McpServer::Stdio {
            name: "t".into(),
            command: python,
            args: vec!["-I".into(), script.display().to_string()],
            env: vec![],
            cwd: None,
        };
        stdio_round_trip(&server, tmp.path()).await;
    }

    /// Servers are often configured as `npx ...`, which on Windows is the script `npx.cmd`: it is found by its
    /// bare name on the PATH the server's own settings give, not only on codezal's.
    #[cfg(windows)]
    #[tokio::test]
    async fn stdio_server_started_from_a_cmd_script_by_its_bare_name() {
        let Some(python) = python() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let script = write_stdio_server(tmp.path());
        let bin = tmp.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(
            bin.join("fake-mcp.cmd"),
            format!("@\"{python}\" -I \"{}\"\r\n", script.display()),
        )
        .unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let server = McpServer::Stdio {
            name: "t".into(),
            command: "fake-mcp".into(),
            args: vec![],
            env: vec![codezal_protocol::acp::EnvVariable {
                name: "PATH".into(),
                value: path.into_string().unwrap(),
            }],
            cwd: None,
        };
        stdio_round_trip(&server, tmp.path()).await;
    }

    /// A streamable HTTP server that needs the Authorization header and answers one call as SSE.
    #[tokio::test]
    async fn http_server_round_trip_with_header() {
        let Some(python) = python() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("srv.py");
        std::fs::write(
            &script,
            r#"
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_DELETE(self):
        self.send_response(204); self.end_headers()
    def do_POST(self):
        m = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.headers.get("Authorization") != "Bearer secret":
            self.send_response(401); self.end_headers(); return
        if "id" not in m:
            self.send_response(202); self.end_headers(); return
        meth = m["method"]
        if meth == "initialize": r = {"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "h", "version": "1"}}
        elif meth == "tools/list": r = {"tools": [{"name": "add", "inputSchema": {"type": "object"}}]}
        else: r = {"content": [{"type": "text", "text": "sum " + str(sum(m["params"]["arguments"].values()))}]}
        if meth == "tools/call":
            body = ("data: " + json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}) + "\n\n").encode()
            self.send_response(200); self.send_header("Content-Type", "text/event-stream")
        else:
            body = json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}).encode()
            self.send_response(200); self.send_header("Content-Type", "application/json")
            if meth == "initialize": self.send_header("Mcp-Session-Id", "s1")
        self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
srv = HTTPServer(("127.0.0.1", 0), H)
print(srv.server_address[1], flush=True)
srv.serve_forever()
"#,
        )
        .unwrap();
        let mut child = tokio::process::Command::new(&python)
            .arg("-I")
            .arg(&script)
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut port = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut port)
            .await
            .unwrap();
        let server = McpServer::Http {
            kind: "http".into(),
            name: "h".into(),
            url: format!("http://127.0.0.1:{}/mcp", port.trim()),
            headers: vec![codezal_protocol::acp::HttpHeader {
                name: "Authorization".into(),
                value: "Bearer secret".into(),
            }],
        };
        let conn = Connection::connect(&server, tmp.path(), &[], None, reqwest::Client::new())
            .await
            .unwrap();
        assert_eq!(conn.list_tools().await.unwrap()[0].name, "add");
        let out = conn.call_tool("add", json!({"a": 1, "b": 2})).await;
        assert_eq!(out.text, "sum 3");
        conn.close().await;
        let _ = child.kill().await;
    }

    /// Python for the test servers: `python3`, or `python` as Windows names it. Without one the tests fail,
    /// since a skip passes in silence and would look as if they ran; with CODEZAL_SKIP_PYTHON_TESTS set they are
    /// skipped instead, as the end-to-end tests are.
    fn python() -> Option<String> {
        let found = ["python3", "python"].iter().find_map(|name| {
            let file = if cfg!(windows) {
                format!("{name}.exe")
            } else {
                name.to_string()
            };
            std::env::split_paths(&std::env::var_os("PATH")?)
                .map(|d| d.join(&file))
                .find(|p| p.is_file())
        });
        if found.is_none() {
            let skip = "CODEZAL_SKIP_PYTHON_TESTS";
            assert!(
                std::env::var_os(skip).is_some(),
                "no python3 on PATH: the MCP tests start their servers with it. Install it, or set {skip}=1 to skip."
            );
            eprintln!("no python3 on PATH and {skip} is set; skipping");
        }
        found.map(|p| p.display().to_string())
    }
}
