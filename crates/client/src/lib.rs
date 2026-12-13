//! An ACP client over a child process's stdin and stdout.
//!
//! The terminal UI and `codezal exec` reach the agent only through ACP, the same way an editor does, so the
//! agent has one interface and the UI cannot depend on its internals. The same client drives another ACP agent
//! named in the config file ([`Launch`]); what that agent offers is read from its `initialize` answer ([`Peer`]).

mod launch;
mod memory;
mod options;
mod peer;
mod subscriptions;

pub use launch::{names as agent_names, Launch};
pub use peer::{AddsToPrompt, AuthMethod, Peer};
pub use subscriptions::{installed, Subscription, SUBSCRIPTIONS};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use codezal_protocol::{
    method, Message, QuestionRequest, QuestionResponse, RequestPermissionRequest,
    RequestPermissionResponse, RpcError, SessionNotification,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};

/// Something the agent sent that the UI has to act on.
pub enum Event {
    Update(SessionNotification),
    /// Answer through `reply`; dropping it answers "cancelled".
    Permission {
        request: RequestPermissionRequest,
        reply: oneshot::Sender<RequestPermissionResponse>,
    },
    /// The model's questions (`_codezal/session/question`). Answer through `reply`; dropping it answers
    /// "cancelled".
    Question {
        request: QuestionRequest,
        reply: oneshot::Sender<QuestionResponse>,
    },
    /// A session with no turn running has news for the model (`_codezal/session/wakeup`): start a turn for it with
    /// `_codezal/session/wake` when ready.
    Wakeup {
        session_id: String,
    },
    /// The agent's output ended.
    Closed,
}

/// Requests waiting for an answer; `None` once the agent's output has ended, so later requests fail at once.
type Pending = Arc<Mutex<Option<HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>>>>;

/// ACP's code for "authentication required".
pub const AUTH_REQUIRED: i64 = -32000;

/// What a front end draws beyond text, which `initialize` tells the agent so it can send it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Draws {
    /// A command's output read from the `terminal_output` and `terminal_exit` of its updates' `_meta` (an
    /// extension other agents share). An agent that knows it then keeps the terminal of a command it left in the
    /// background open until the command ends, which is the only way such a command is seen to run on; the output
    /// moves from the call's content into `_meta`, so a front end that does not read it asks without.
    pub terminals: bool,
    /// Pictures a reply puts in Markdown (`![…](path)`), which Codezal's agent then tells its model it may show.
    pub pictures: bool,
}

pub struct AcpClient {
    out: mpsc::UnboundedSender<String>,
    next_id: AtomicI64,
    pending: Pending,
    child: tokio::sync::Mutex<Option<Child>>,
    /// Set by [`AcpClient::initialize`].
    peer: OnceLock<Peer>,
    /// Whether a stop goes to the agent's whole process group: another agent may run its work in programs of its
    /// own, which a signal to it alone would leave running. Codezal's agent stops its commands itself. Where there
    /// are no signals the agent is stopped by closing its stdin, and this is not read.
    #[cfg_attr(not(unix), allow(dead_code))]
    stop_group: bool,
    /// What it takes to show each session's options in the front ends' forms; see [`options`].
    options: options::Options,
    /// The `codezal` program that gives another agent Codezal's memory; see [`AcpClient::share_memory`].
    memory: OnceLock<PathBuf>,
    /// The memory each session was opened with (`None`: it got none), given again when it opens again; see
    /// [`memory`].
    memory_given: Mutex<HashMap<String, Option<String>>>,
}

#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
/// The agent talks over pipes and runs its own commands without a console, so it needs none either. Without this,
/// a window app (which has no console) starting it would open an empty console window beside it.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

impl AcpClient {
    /// Starts `exe args...` with stderr going to `stderr_log` (or nowhere).
    pub async fn spawn(
        exe: &Path,
        args: &[&str],
        stderr_log: Option<&Path>,
    ) -> Result<(Arc<AcpClient>, mpsc::UnboundedReceiver<Event>)> {
        let launch = Launch {
            program: exe.to_path_buf(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: Vec::new(),
            name: None,
        };
        Self::start(&launch, stderr_log).await
    }

    /// Starts the agent `launch` describes, with stderr going to `stderr_log` (or nowhere).
    pub async fn start(
        launch: &Launch,
        stderr_log: Option<&Path>,
    ) -> Result<(Arc<AcpClient>, mpsc::UnboundedReceiver<Event>)> {
        let stderr = match stderr_log {
            Some(p) => {
                if let Some(dir) = p.parent() {
                    std::fs::create_dir_all(dir).ok();
                }
                Stdio::from(
                    std::fs::File::create(p)
                        .with_context(|| format!("creating {}", p.display()))?,
                )
            }
            None => Stdio::null(),
        };
        let exe = &launch.program;
        // A bare name is looked up as the shell would, including the `.cmd` scripts package managers install on
        // Windows.
        let program = match exe.to_str() {
            Some(name) if !launch.is_codezal() => codezal_exec::program(name, &launch.env),
            _ => exe.clone(),
        };
        let mut cmd = Command::new(&program);
        cmd.args(&launch.args)
            .envs(launch.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .kill_on_drop(true);
        // Its own process group: a Ctrl-C in the terminal goes to the client, which turns it into
        // session/cancel, instead of killing the agent. The agent still exits when its stdin closes.
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(line) = out_rx.recv().await {
                if line.is_empty() {
                    // Closing stdin is how the agent is told to stop where there are no signals.
                    break;
                }
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
        });
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let client = Arc::new(AcpClient {
            out: out_tx,
            next_id: AtomicI64::new(1),
            pending: Arc::new(Mutex::new(Some(HashMap::new()))),
            child: tokio::sync::Mutex::new(Some(child)),
            peer: OnceLock::new(),
            stop_group: !launch.is_codezal(),
            options: options::Options::default(),
            memory: OnceLock::new(),
            memory_given: Mutex::default(),
        });
        let pending = client.pending.clone();
        let out = client.out.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                match Message::parse(&line) {
                    Ok(Message::Response { id, result }) => {
                        let tx = id
                            .as_i64()
                            .and_then(|id| pending.lock().ok()?.as_mut()?.remove(&id));
                        if let Some(tx) = tx {
                            let _ = tx.send(result);
                        }
                    }
                    Ok(Message::Notification { method, params })
                        if method == method::SESSION_UPDATE =>
                    {
                        match serde_json::from_value::<SessionNotification>(params) {
                            Ok(n) => {
                                let _ = ev_tx.send(Event::Update(n));
                            }
                            Err(e) => tracing::debug!("unreadable session update: {e}"),
                        }
                    }
                    Ok(Message::Notification { method, params })
                        if method == method::SESSION_WAKEUP =>
                    {
                        if let Some(id) = params.get("sessionId").and_then(Value::as_str) {
                            let _ = ev_tx.send(Event::Wakeup {
                                session_id: id.to_string(),
                            });
                        }
                    }
                    Ok(Message::Notification { .. }) => {}
                    Ok(Message::Request { id, method, params }) => {
                        if method == method::SESSION_REQUEST_PERMISSION {
                            if let Ok(request) =
                                serde_json::from_value::<RequestPermissionRequest>(params.clone())
                            {
                                let (reply, answer) = oneshot::channel();
                                let _ = ev_tx.send(Event::Permission { request, reply });
                                let out = out.clone();
                                tokio::spawn(async move {
                                    let result = match answer.await {
                                        Ok(r) => serde_json::to_value(r)
                                            .map_err(|e| RpcError::internal(e.to_string())),
                                        Err(_) => Ok(json!({"outcome": {"outcome": "cancelled"}})),
                                    };
                                    let _ = out.send(Message::Response { id, result }.to_line());
                                });
                                continue;
                            }
                        }
                        if method == method::SESSION_QUESTION {
                            if let Ok(request) = serde_json::from_value::<QuestionRequest>(params) {
                                let (reply, answer) = oneshot::channel();
                                let _ = ev_tx.send(Event::Question { request, reply });
                                let out = out.clone();
                                tokio::spawn(async move {
                                    let answer =
                                        answer.await.unwrap_or(QuestionResponse::Cancelled);
                                    let result = serde_json::to_value(answer)
                                        .map_err(|e| RpcError::internal(e.to_string()));
                                    let _ = out.send(Message::Response { id, result }.to_line());
                                });
                                continue;
                            }
                        }
                        let _ = out.send(
                            Message::Response {
                                id,
                                result: Err(RpcError::method_not_found(&method)),
                            }
                            .to_line(),
                        );
                    }
                    Err(e) => tracing::debug!("unreadable line from the agent: {e}"),
                }
            }
            if let Ok(mut p) = pending.lock() {
                *p = None;
            }
            let _ = ev_tx.send(Event::Closed);
        });
        Ok((client, ev_rx))
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        if let Some(peer) = self.peer.get().filter(|p| !p.codezal) {
            if Peer::codezal_only(method) {
                return Err(RpcError::new(
                    -32601,
                    format!(
                        "{} does not offer this; it is part of Codezal's own agent",
                        peer.title
                    ),
                ));
            }
        }
        if let Some((sid, value)) = self.options.switch(method, &params) {
            self.call(
                options::SET_MODEL,
                json!({"sessionId": sid, "modelId": value}),
            )
            .await?;
            return Ok(self.options.switched(&sid, &value));
        }
        let mut params = self.options.outgoing(method, params);
        let asked = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(cwd) = self.memory_server_for(method, &params) {
            if let Some(codezal) = self.memory.get() {
                memory::add_server(&mut params, codezal, &cwd);
            }
        }
        let memory = self.memory_for(method, &params, asked.as_deref()).await;
        if let Some((Some(text), way)) = &memory {
            memory::add(&mut params, text.clone(), *way);
        }
        if method == method::SESSION_CLOSE {
            if let (Some(sid), Ok(mut given)) = (&asked, self.memory_given.lock()) {
                given.remove(sid);
            }
        }
        let mut answer = self.call(method, params).await?;
        self.options.adapt(method, asked.as_deref(), &mut answer);
        let opened = answer
            .get("sessionId")
            .and_then(Value::as_str)
            .or(asked.as_deref());
        if let (Some((text, _)), Some(sid), Ok(mut given)) =
            (memory, opened, self.memory_given.lock())
        {
            given.insert(sid.to_string(), text);
        }
        Ok(answer)
    }

    /// Has the sessions of another agent opened with Codezal's memory, which `codezal` (the program at that path)
    /// prints for each working folder; see [`memory`]. Codezal's own agent has it in its prompt already.
    pub fn share_memory(&self, codezal: PathBuf) {
        let _ = self.memory.set(codezal);
    }

    /// The working folder whose memory's MCP server goes in the session request `method` opens: for another agent
    /// that takes no text for its system prompt. The server reads the notes anew each time it starts, and its
    /// command is the same each time, so a session opened again is asked for nothing new.
    fn memory_server_for(&self, method: &str, params: &Value) -> Option<String> {
        self.memory.get()?;
        let cwd = memory::wants(method, params)?;
        self.peer
            .get()
            .filter(|p| !p.codezal && p.adds_to_prompt.is_none())?;
        Some(cwd)
    }

    /// The memory to add to the system prompt of the session request `method` opens, and how the agent takes it;
    /// `None` when it is not for this request. The text is what `session` was opened with before, which may be
    /// none, else what `codezal` prints now.
    async fn memory_for(
        &self,
        method: &str,
        params: &Value,
        session: Option<&str>,
    ) -> Option<(Option<String>, AddsToPrompt)> {
        let codezal = self.memory.get()?;
        let cwd = memory::wants(method, params)?;
        let way = self
            .peer
            .get()
            .filter(|p| !p.codezal)
            .and_then(|p| p.adds_to_prompt)?;
        // A fork is a session of its own, which reads the notes anew.
        let before = session
            .filter(|_| method != method::SESSION_FORK_AT_CURSOR)
            .and_then(|sid| self.memory_given.lock().ok()?.get(sid).cloned());
        let text = match before {
            Some(text) => text,
            None => memory::section(codezal, &cwd).await,
        };
        Some((text, way))
    }

    /// Sends request `method` and waits for its answer.
    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        match self.pending.lock() {
            Ok(mut p) => match p.as_mut() {
                Some(map) => {
                    map.insert(id, tx);
                }
                None => return Err(RpcError::internal("the agent exited")),
            },
            Err(_) => return Err(RpcError::internal("client lock poisoned")),
        }
        let _ = self.out.send(
            Message::Request {
                id: json!(id),
                method: method.into(),
                params,
            }
            .to_line(),
        );
        rx.await
            .unwrap_or_else(|_| Err(RpcError::internal("the agent exited")))
    }

    pub fn notify(&self, method: &str, params: Value) {
        let _ = self.out.send(
            Message::Notification {
                method: method.into(),
                params,
            }
            .to_line(),
        );
    }

    /// Starts the connection. An `interactive` client has a person in front of it and takes the model's
    /// questions whole, and starts a turn when an idle session has news; one that is not (`codezal exec`) says so,
    /// and the model is told to decide itself.
    pub async fn initialize(&self, interactive: bool) -> Result<Value, RpcError> {
        self.initialize_with(interactive, Draws::default()).await
    }

    /// [`AcpClient::initialize`], for a front end that draws more than text ([`Draws`]).
    pub async fn initialize_with(
        &self,
        interactive: bool,
        draws: Draws,
    ) -> Result<Value, RpcError> {
        let answer = self.ask_initialize(interactive, draws).await?;
        // Another version's updates would not read as this one's, and would be dropped without a word.
        let version = answer.get("protocolVersion").and_then(Value::as_u64);
        if version != Some(u64::from(codezal_protocol::PROTOCOL_VERSION)) {
            let spoken = version.map_or("no version".to_string(), |v| format!("version {v}"));
            return Err(RpcError::new(
                -32603,
                format!(
                    "the agent speaks ACP {spoken}; Codezal speaks version {}",
                    codezal_protocol::PROTOCOL_VERSION
                ),
            ));
        }
        let _ = self.peer.set(Peer::from_initialize(&answer));
        Ok(answer)
    }

    /// The text for a failed request: for another agent asking to be signed in, the ways it lists
    /// ([`Peer::sign_in_hint`]); otherwise the error's message and its details.
    pub fn failure_text(&self, e: &RpcError) -> String {
        match self.peer.get() {
            Some(p) if !p.codezal && e.code == AUTH_REQUIRED => p.sign_in_hint(),
            _ => error_text(e),
        }
    }

    /// The agent as it described itself, once [`AcpClient::initialize`] has been answered.
    pub fn peer(&self) -> Option<&Peer> {
        self.peer.get()
    }

    async fn ask_initialize(&self, interactive: bool, draws: Draws) -> Result<Value, RpcError> {
        let mut codezal = if interactive {
            json!({"question": true, "wake": true})
        } else {
            json!({"interactive": false})
        };
        if let (true, Some(c)) = (draws.pictures, codezal.as_object_mut()) {
            c.insert("pictures".into(), true.into());
        }
        let terminals = draws.terminals;
        self.request(
            method::INITIALIZE,
            json!({
                "protocolVersion": codezal_protocol::PROTOCOL_VERSION,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false,
                    // Another agent then says where its sessions can be branched (ACP's session cursors);
                    // a client that does not branch them passes the news over.
                    "session": {"cursors": {}},
                    "_meta": if terminals {
                        // A subagent's words then come too, marked like its calls with the call that started it.
                        json!({"codezal": codezal, "terminal_output": true, "terminal_output_delta": true, "subagent-transcript": true})
                    } else {
                        json!({"codezal": codezal})
                    },
                },
                "clientInfo": {"name": "codezal", "version": env!("CARGO_PKG_VERSION")}
            }),
        )
        .await
    }

    pub fn cancel(&self, session_id: &str) {
        self.notify(method::SESSION_CANCEL, json!({"sessionId": session_id}));
    }

    /// Asks the agent to stop (SIGTERM, or its stdin closing where there are no signals: it cancels running
    /// turns and stops its commands) and waits for it, killing it if it takes too long.
    pub async fn shutdown(&self) {
        if let Some(mut child) = self.child.lock().await.take() {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                // The child leads its own process group (see `start`), so `-pid` is that group.
                let target = if self.stop_group {
                    -(pid as i32)
                } else {
                    pid as i32
                };
                // SAFETY: plain kill on our own child's pid or the group it leads.
                unsafe {
                    libc::kill(target, libc::SIGTERM);
                }
            }
            #[cfg(not(unix))]
            let _ = self.out.send(String::new());
            if tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
            }
        }
    }
}

/// An error's message with the details its data carries: the message alone ("Authentication required") cannot tell
/// a provider with no key from one that refused its key, nor say which provider it was.
pub fn error_text(e: &RpcError) -> String {
    match e
        .data
        .as_ref()
        .and_then(|d| d.get("details"))
        .and_then(Value::as_str)
    {
        Some(d) => format!("{}: {d}", e.message),
        None => e.message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_says_its_details() {
        let e = RpcError::auth_required(
            "provider_auth",
            "the provider rejected the credentials (HTTP 401): invalid x-api-key",
        );
        assert_eq!(
            error_text(&e),
            "Authentication required: the provider rejected the credentials (HTTP 401): invalid x-api-key"
        );
        assert_eq!(
            error_text(&RpcError::new(AUTH_REQUIRED, "Authentication required")),
            "Authentication required"
        );
    }

    /// Writes an executable script `name` holding `text` in `dir`.
    #[cfg(unix)]
    fn script(dir: &Path, name: &str, text: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    /// Starts an agent that answers `initialize` with `capabilities` and every other request with a session, and
    /// writes down what it was asked in `dir/asked`; it gets the memory from a `codezal` that prints `dir/notes`.
    #[cfg(unix)]
    async fn fake_agent(dir: &Path, capabilities: &str) -> Arc<AcpClient> {
        let agent = script(
            dir,
            "agent",
            &format!(
                r#"#!/bin/sh
while IFS= read -r line; do
  echo "$line" >> '{log}'
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  [ -z "$id" ] && continue
  case "$line" in
    *'"initialize"'*) r='{{"protocolVersion":1,"agentCapabilities":{capabilities},"agentInfo":{{"name":"other"}}}}' ;;
    *) r='{{"sessionId":"s1"}}' ;;
  esac
  printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$r"
done
"#,
                log = dir.join("asked").display()
            ),
        );
        let codezal = script(
            dir,
            "codezal",
            &format!("#!/bin/sh\ncat '{}'\n", dir.join("notes").display()),
        );
        let launch = Launch {
            program: agent,
            args: Vec::new(),
            env: Vec::new(),
            name: Some("other".into()),
        };
        let (client, _events) = AcpClient::start(&launch, None).await.unwrap();
        client.initialize(true).await.unwrap();
        client.share_memory(codezal);
        client
    }

    /// The `params` at `pointer` of each request the fake agent was asked.
    #[cfg(unix)]
    fn asked(dir: &Path, pointer: &str) -> Vec<Value> {
        std::fs::read_to_string(dir.join("asked"))
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|v| v.pointer(pointer).cloned())
            .collect()
    }

    /// Another agent that takes ACP's `systemPrompt` gets the memory as a session opens, and the same text when
    /// that session opens again, however the notes changed; a closed session gets them anew.
    #[cfg(unix)]
    #[tokio::test]
    async fn another_agent_s_session_keeps_the_memory_it_opened_with() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("notes"), "first").unwrap();
        let client = fake_agent(dir, r#"{"sessionCapabilities":{"systemPrompt":{}}}"#).await;
        let open = json!({"cwd": "/p", "mcpServers": []});
        client.request("session/new", open).await.unwrap();
        std::fs::write(dir.join("notes"), "second").unwrap();
        let load = json!({"sessionId": "s1", "cwd": "/p", "mcpServers": []});
        client.request("session/load", load.clone()).await.unwrap();
        client
            .request(method::SESSION_CLOSE, json!({"sessionId": "s1"}))
            .await
            .unwrap();
        client.request("session/load", load).await.unwrap();
        client.shutdown().await;
        assert_eq!(
            asked(dir, "/params/systemPrompt/content/0/text"),
            ["first", "first", "second"]
        );
        // It has the memory in its prompt, so no server of it.
        assert!(asked(dir, "/params/mcpServers")
            .iter()
            .all(|s| s == &json!([])));
    }

    /// Another agent that takes no text for its system prompt gets the memory's MCP server in its sessions.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_agent_without_a_prompt_to_add_to_gets_the_memory_s_server() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let client = fake_agent(dir, r#"{"loadSession":true}"#).await;
        let open = json!({"cwd": "/p", "mcpServers": [{"name": "docs", "command": "docs", "args": [], "env": []}]});
        client.request("session/new", open).await.unwrap();
        client.shutdown().await;
        let servers = asked(dir, "/params/mcpServers");
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0][0]["name"], "docs");
        assert_eq!(servers[0][1]["name"], "codezal-memory");
        assert_eq!(
            servers[0][1]["args"],
            json!(["memory", "mcp", "--cwd", "/p"])
        );
        assert!(asked(dir, "/params/systemPrompt").is_empty());
    }
}
