//! An ACP client over a child process's stdin and stdout.
//!
//! The terminal UI and `codezal exec` reach the agent only through ACP, the same way an editor does, so the
//! agent has one interface and the UI cannot depend on its internals.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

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

pub struct AcpClient {
    out: mpsc::UnboundedSender<String>,
    next_id: AtomicI64,
    pending: Pending,
    child: tokio::sync::Mutex<Option<Child>>,
}

#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

impl AcpClient {
    /// Starts `exe args...` with stderr going to `stderr_log` (or nowhere).
    pub async fn spawn(
        exe: &Path,
        args: &[&str],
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
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .kill_on_drop(true);
        // Its own process group: a Ctrl-C in the terminal goes to the client, which turns it into
        // session/cancel, instead of killing the agent. The agent still exits when its stdin closes.
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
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
        let codezal = if interactive {
            json!({"question": true, "wake": true})
        } else {
            json!({"interactive": false})
        };
        self.request(
            method::INITIALIZE,
            json!({
                "protocolVersion": codezal_protocol::PROTOCOL_VERSION,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false,
                    "_meta": {"codezal": codezal},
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
                // SAFETY: plain kill on our own child's pid.
                unsafe {
                    libc::kill(pid as i32, libc::SIGTERM);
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
