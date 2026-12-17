//! ACP over a pair of byte streams, one JSON-RPC message per line.
//!
//! The read loop never waits for a request to finish: each request runs in its own task, so a permission
//! answer, a cancel or a steering message is read while a turn is running. All output goes through one writer
//! task, so a request's notifications always reach the client before its response.

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codezal_protocol::{
    method, Alarm, ContentBlock, ForkParams, GoalParams, HistoryParams, Job, JobsResult,
    LoadSessionRequest, McpServer, Message, NewSessionRequest, PromptRequest, QuestionRequest,
    QuestionResponse, RenameParams, RequestPermissionRequest, RequestPermissionResponse,
    RewindParams, RpcError, SessionIdParams, SessionNotification, SessionUpdate,
    SetConfigOptionRequest, SetModeRequest, SetProviderRequest, SteeringRequest, StopJobParams,
    StopSubagentParams, PROTOCOL_VERSION,
};
use codezal_providers::{ApiType, ProviderConfig};
use codezal_tools::mcp::{Connection, ListResources, McpTool, ReadResource};
use futures::FutureExt;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::config::{
    ConfiguredMcp, MODE_ASK, MODE_AUTO, MODE_FULL_ACCESS, MODE_PLAN, MODE_SANDBOX,
};

/// How long a session waits for its MCP servers to start and list their tools.
const MCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a started server may take to list its prompts.
const MCP_LIST_TIMEOUT: Duration = Duration::from_secs(10);
use crate::convert::replay;
use crate::session::McpServerState;
use crate::subagent::SubagentTool;
use crate::{Asking, Client, Engine, Session};

mod listing;
mod memory;
mod review;
mod settings;
mod setup;
mod side;
mod skills;

/// The client end of the connection, as the engine sees it.
pub struct Peer {
    out: mpsc::UnboundedSender<String>,
    next_id: AtomicI64,
    pending: Mutex<HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>>,
    /// `clientCapabilities` from the client's `initialize`, which say how the model's questions reach it.
    capabilities: Mutex<Value>,
}

impl Peer {
    fn send(&self, msg: Message) {
        let _ = self.out.send(msg.to_line());
    }

    fn resolve(&self, id: &Value, result: Result<Value, RpcError>) {
        let Some(id) = id.as_i64() else { return };
        let tx = self.pending.lock().ok().and_then(|mut p| p.remove(&id));
        if let Some(tx) = tx {
            let _ = tx.send(result);
        }
    }

    /// Sends a request to the client; the receiver yields its answer.
    fn start_request(
        &self,
        method: &str,
        params: Value,
    ) -> (i64, oneshot::Receiver<Result<Value, RpcError>>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut p) = self.pending.lock() {
            p.insert(id, tx);
        }
        self.send(Message::Request {
            id: json!(id),
            method: method.into(),
            params,
        });
        (id, rx)
    }

    fn forget(&self, id: i64) {
        if let Ok(mut p) = self.pending.lock() {
            p.remove(&id);
        }
    }

    /// Sends a request to the client and waits for its answer, read as `T`.
    async fn ask<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl serde::Serialize,
    ) -> Result<T, RpcError> {
        let params = serde_json::to_value(params).map_err(|e| RpcError::internal(e.to_string()))?;
        // If the turn is cancelled while this waits, the future is dropped and the guard forgets the request.
        struct Forget<'a>(&'a Peer, i64);
        impl Drop for Forget<'_> {
            fn drop(&mut self) {
                self.0.forget(self.1);
            }
        }
        let (id, rx) = self.start_request(method, params);
        let _guard = Forget(self, id);
        let v = rx
            .await
            .unwrap_or_else(|_| Err(RpcError::internal("the client went away")));
        serde_json::from_value(v?)
            .map_err(|e| RpcError::invalid_params(format!("bad answer to {method}: {e}")))
    }

    fn set_capabilities(&self, capabilities: Value) {
        if let Ok(mut c) = self.capabilities.lock() {
            *c = capabilities;
        }
    }
}

/// How a client with these `clientCapabilities` is asked the model's questions.
fn asking(capabilities: &Value) -> Asking {
    let codezal = capabilities.pointer("/_meta/codezal");
    let flag = |name: &str| codezal.and_then(|c| c.get(name)).and_then(Value::as_bool);
    if flag("interactive") == Some(false) {
        Asking::Nobody
    } else if flag("question") == Some(true) {
        Asking::Questions
    } else {
        Asking::Permission
    }
}

#[async_trait::async_trait]
impl Client for Peer {
    fn notify(&self, n: SessionNotification) {
        match serde_json::to_value(&n) {
            Ok(params) => self.send(Message::Notification {
                method: method::SESSION_UPDATE.into(),
                params,
            }),
            Err(e) => tracing::error!("cannot encode a session update: {e}"),
        }
    }

    async fn request_permission(
        &self,
        req: RequestPermissionRequest,
    ) -> Result<RequestPermissionResponse, RpcError> {
        self.ask(method::SESSION_REQUEST_PERMISSION, &req).await
    }

    fn asking(&self) -> Asking {
        self.capabilities
            .lock()
            .map(|c| asking(&c))
            .unwrap_or(Asking::Permission)
    }

    async fn question(&self, req: QuestionRequest) -> Result<QuestionResponse, RpcError> {
        self.ask(method::SESSION_QUESTION, &req).await
    }

    fn wakes(&self) -> bool {
        self.capabilities
            .lock()
            .is_ok_and(|c| c.pointer("/_meta/codezal/wake").and_then(Value::as_bool) == Some(true))
    }

    fn shows_pictures(&self) -> bool {
        self.capabilities.lock().is_ok_and(|c| {
            c.pointer("/_meta/codezal/pictures")
                .and_then(Value::as_bool)
                == Some(true)
        })
    }

    fn wakeup(&self, session_id: &str) {
        self.send(Message::Notification {
            method: method::SESSION_WAKEUP.into(),
            params: json!({ "sessionId": session_id }),
        });
    }
}

/// Serves one client until its input ends.
pub async fn serve<R, W>(engine: Arc<Engine>, input: R, output: W)
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(line) = rx.recv().await {
            if output.write_all(line.as_bytes()).await.is_err()
                || output.write_all(b"\n").await.is_err()
                || output.flush().await.is_err()
            {
                break;
            }
        }
    });
    let peer = Arc::new(Peer {
        out: tx,
        next_id: AtomicI64::new(0),
        pending: Mutex::new(HashMap::new()),
        capabilities: Mutex::new(Value::Null),
    });
    let mut lines = BufReader::new(input).lines();
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        let line = match lines.next_line().await {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => {
                tracing::warn!("reading from the client failed: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        match Message::parse(&line) {
            Err(e) => peer.send(Message::Response {
                id: Value::Null,
                result: Err(e),
            }),
            Ok(Message::Response { id, result }) => peer.resolve(&id, result),
            Ok(Message::Notification { method, params }) => {
                handle_notification(&engine, &method, params)
            }
            Ok(Message::Request { id, method, params })
                if method == method::SESSION_PROMPT || method == method::SESSION_WAKE =>
            {
                // The turn is reserved here, in message order, so a cancel sent right after the prompt finds it.
                // A wake has no prompt: the session's news is its message.
                let started = if method == method::SESSION_PROMPT {
                    parse::<PromptRequest>(params).and_then(|req| {
                        let warm = keep_cache_warm(req.meta.as_ref())?;
                        let hour = Some(cache_hour(req.meta.as_ref())?);
                        Ok((req.session_id, Some(req.prompt), warm, hour))
                    })
                } else {
                    parse::<SessionIdParams>(params).map(|p| (p.session_id, None, None, None))
                }
                .and_then(|(sid, prompt, warm, hour)| {
                    let s = session(&engine, &sid)?;
                    let start = s.begin_turn()?;
                    s.keep_warm_for(warm);
                    // A wake keeps the lifetime the last prompt asked: another would write the context again.
                    if let Some(hour) = hour {
                        s.cache_hour_for(hour);
                    }
                    Ok((s, start, prompt))
                });
                match started {
                    Err(e) => peer.send(Message::Response { id, result: Err(e) }),
                    Ok((s, start, prompt)) => {
                        let (engine, peer) = (engine.clone(), peer.clone());
                        tasks.spawn(async move {
                            let client: Arc<dyn Client> = peer.clone();
                            let result = match prompt {
                                Some(p) => answered(s.run_prompt(&engine, &client, start, p)).await,
                                None => answered(s.run_wake(&engine, &client, start)).await,
                            }
                            .and_then(to_value);
                            peer.send(Message::Response { id, result });
                        });
                    }
                }
            }
            Ok(Message::Request { id, method, params }) => {
                let (engine, peer) = (engine.clone(), peer.clone());
                tasks.spawn(async move {
                    let session_id = params
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let result = answered(handle(&engine, &peer, &method, params)).await;
                    let opened = match (&result, method.as_str()) {
                        (Ok(v), method::SESSION_NEW) => v
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        (Ok(_), method::SESSION_LOAD | method::SESSION_RESUME) => session_id,
                        _ => None,
                    };
                    peer.send(Message::Response { id, result });
                    // After the response, so the client knows the session the update is for.
                    if let Some(s) = opened.and_then(|id| engine.session(&id)) {
                        announce_commands(&engine, &peer, &s);
                        s.watch(peer.clone());
                    }
                });
            }
        }
        while tasks.try_join_next().is_some() {}
    }
    // The client is gone: stop turns, give them a moment to write their history, then close MCP servers.
    engine.cancel_all();
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    for s in engine.all_sessions() {
        // A waiter holds the client, which would keep the writer below waiting for more.
        s.wake.close();
        s.stop_keeping_warm();
        close_mcp(&s).await;
    }
    drop(peer);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
}

/// Tells the client which commands the session takes: `/compact`, `/init`, `/review`, the `/skill:<name>` commands
/// of the session's folder and the prompts of its MCP servers.
fn announce_commands(engine: &Engine, peer: &Arc<Peer>, s: &Session) {
    let mut commands = vec![json!({
        "name": "compact",
        "description": "Summarise the conversation so far to free context",
        "input": {"hint": "focus (optional)"},
    })];
    commands.extend(crate::commands::announced());
    commands.extend(crate::prompt::skill_commands(&crate::prompt::skills(
        &s.cwd,
        engine.home(),
    )));
    if let Ok(prompts) = s.mcp_prompts.lock() {
        commands.extend(prompts.iter().map(|p| {
            json!({
                "name": p.command,
                "description": if p.def.description.is_empty() {
                    format!("A prompt from MCP server `{}`", p.conn.name)
                } else {
                    p.def.description.clone()
                },
                "input": {"hint": p.usage()},
            })
        }));
    }
    peer.notify(SessionNotification {
        session_id: s.id.clone(),
        update: SessionUpdate::AvailableCommandsUpdate {
            available_commands: commands,
        },
    });
}

fn handle_notification(engine: &Arc<Engine>, method: &str, params: Value) {
    if method == method::SESSION_CANCEL {
        if let Ok(p) = serde_json::from_value::<SessionIdParams>(params) {
            if let Some(s) = engine.session(&p.session_id) {
                s.cancel();
            }
        }
    }
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| RpcError::invalid_params(e.to_string()))
}

fn to_value<T: serde::Serialize>(v: T) -> Result<Value, RpcError> {
    serde_json::to_value(v).map_err(|e| RpcError::internal(e.to_string()))
}

/// Session `id` and the sessions it was branched from, nearest first. Bounded, so that files naming each other
/// in a loop cannot hold it.
fn lineage<'a>(store: &'a codezal_store::Store, id: &str) -> impl Iterator<Item = String> + 'a {
    std::iter::successors(Some(id.to_string()), move |id| store.branch_of(id)).take(64)
}

fn session(engine: &Engine, id: &str) -> Result<Arc<Session>, RpcError> {
    engine
        .session(id)
        .ok_or_else(|| RpcError::resource_not_found(format!("session {id} is not open")))
}

async fn handle(
    engine: &Arc<Engine>,
    peer: &Arc<Peer>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    let client: Arc<dyn Client> = peer.clone();
    match method {
        method::INITIALIZE => {
            // Kept for the connection: they say how the model's questions reach this client.
            peer.set_capabilities(
                params
                    .get("clientCapabilities")
                    .cloned()
                    .unwrap_or_default(),
            );
            Ok(initialize())
        }
        method::AUTHENTICATE => Ok(json!({})),
        method::SESSION_NEW => {
            let req: NewSessionRequest = parse(params)?;
            let cwd = absolute_cwd(&req.cwd)?;
            let instructions = client_instructions(req.meta.as_ref())?;
            let direct_tools = client_direct_tools(req.meta.as_ref())?;
            let id = uuid::Uuid::new_v4().to_string();
            engine
                .store
                .create(&id, &cwd, None, None)
                .map_err(|e| RpcError::internal(format!("{e:#}")))?;
            let mut s = Session::new(id.clone(), cwd, vec![], None, engine.default_mode());
            s.instructions = instructions;
            s.direct_tools = direct_tools;
            let project_problems = apply_project(engine, &mut s);
            let s = Arc::new(s);
            s.add_tool(Arc::new(SubagentTool::new(&s.cwd, engine.home())));
            let (servers, mut problems) = session_servers(engine, &s.cwd, &req.mcp_servers);
            problems.extend(project_problems);
            problems.extend(connect_mcp(engine, &s, &servers).await);
            engine.insert_session(s.clone());
            let mut v = session_state(engine, &s).await;
            if let Some(fields) = v.as_object_mut() {
                fields.insert("sessionId".to_string(), json!(id));
            }
            add_problems(&mut v, engine, problems);
            Ok(v)
        }
        method::SESSION_LOAD | method::SESSION_RESUME => {
            let req: LoadSessionRequest = parse(params)?;
            let (s, skipped, problems) = open_session(engine, &req).await?;
            if method == method::SESSION_LOAD {
                replay_history(&client, &s).await;
            }
            // Said in the conversation, where any client shows it, so a gap in the history is not a surprise.
            if !skipped.is_empty() {
                client.notify(SessionNotification {
                    session_id: s.id.clone(),
                    update: SessionUpdate::AgentMessageChunk {
                        content: ContentBlock::text(skipped_note(&skipped)),
                        message_id: None,
                        meta: None,
                    },
                });
            }
            client.notify(SessionNotification {
                session_id: s.id.clone(),
                update: s.usage(engine).await,
            });
            let mut v = session_state(engine, &s).await;
            add_problems(&mut v, engine, problems);
            Ok(v)
        }
        method::SESSION_LIST => listing::list(engine, &params),
        method::SESSION_ARCHIVE => listing::archive(engine, params),
        method::SESSION_CLOSE => {
            let p: SessionIdParams = parse(params)?;
            let open = engine.remove_session(&p.session_id);
            // One closed before anything was written in it leaves nothing to open again. One with a turn still
            // running keeps its start, so the message that turn writes still makes its file.
            if !open.as_ref().is_some_and(|s| s.is_running()) {
                engine.store.discard_unsaved(&p.session_id);
            }
            if let Some(s) = open {
                s.cancel();
                s.wake.close();
                s.stop_keeping_warm();
                close_mcp(&s).await;
                if s.parent.is_none() {
                    s.jobs.stop_all();
                }
            }
            Ok(json!({}))
        }
        method::SESSION_DELETE => {
            let p: SessionIdParams = parse(params)?;
            side::close_sides(engine, &p.session_id).await;
            if let Some(s) = engine.remove_session(&p.session_id) {
                s.cancel();
                s.wake.close();
                s.stop_keeping_warm();
                close_mcp(&s).await;
                if s.parent.is_none() {
                    s.jobs.stop_all();
                }
            }
            engine
                .store
                .delete(&p.session_id)
                .map_err(|e| RpcError::invalid_params(format!("{e:#}")))?;
            Ok(json!({}))
        }
        method::SESSION_CHECKPOINTS => {
            let p: SessionIdParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            let list: Vec<Value> = s
                .checkpoints()
                .await
                .into_iter()
                .map(|c| json!({"index": c.index, "text": c.text, "files": c.files}))
                .collect();
            Ok(json!({ "checkpoints": list }))
        }
        method::SESSION_STOP_SUBAGENT => {
            let p: StopSubagentParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            if !s.stop_subagent(&p.tool_call_id) {
                return Err(RpcError::resource_not_found(format!(
                    "no subagent of {} is running in this turn",
                    p.tool_call_id
                )));
            }
            Ok(json!({}))
        }
        method::SESSION_JOBS => {
            let p: SessionIdParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            let jobs = s
                .jobs
                .list()
                .into_iter()
                .map(|j| Job {
                    id: j.id,
                    command: j.command,
                    path: j.path.display().to_string(),
                    seconds: j.running_for.as_secs_f64(),
                    bytes: j.bytes,
                    ended: j.ended.map(|e| e.to_string()),
                })
                .collect();
            let alarm = s.wake.waiting().map(|(left, note)| Alarm {
                seconds: left.as_secs_f64(),
                note,
            });
            Ok(serde_json::to_value(JobsResult { jobs, alarm }).unwrap_or_default())
        }
        method::SESSION_CANCEL_ALARM => {
            let p: SessionIdParams = parse(params)?;
            session(engine, &p.session_id)?.wake.cancel();
            Ok(json!({}))
        }
        method::SESSION_STOP_JOB => {
            let p: StopJobParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            let ended = s
                .jobs
                .stop(&p.id)
                .await
                .map_err(RpcError::resource_not_found)?;
            Ok(json!({ "ended": ended.to_string() }))
        }
        method::SESSION_HISTORY => {
            let p: HistoryParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            let open = s.children.lock().await.get(&p.subagent_id).cloned();
            let (items, registry) = match open {
                // As it stands, mid-turn too: each response and each result is in it once it is complete.
                Some(child) => (child.state.lock().await.items.clone(), child.registry()),
                // Read only; opening it would start its MCP servers to show a finished history.
                None => {
                    let data = engine
                        .store
                        .load(&p.subagent_id)
                        .map_err(|e| RpcError::internal(format!("{e:#}")))?
                        // A branch shows the subagents of the conversation it copied as well.
                        .filter(|d| {
                            d.parent
                                .as_deref()
                                .is_some_and(|p| lineage(&engine.store, &s.id).any(|id| id == p))
                        })
                        .ok_or_else(|| {
                            RpcError::resource_not_found(format!(
                                "no subagent {} in this session",
                                p.subagent_id
                            ))
                        })?;
                    (data.items, crate::session::base_tools())
                }
            };
            Ok(json!({ "updates": replay(&items, &registry) }))
        }
        method::SESSION_REWIND => {
            let p: RewindParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            let r = s.rewind(engine, p.index, p.files).await?;
            replay_history(&client, &s).await;
            Ok(json!({ "text": r.text, "paths": r.paths }))
        }
        method::SESSION_FORK => {
            let p: ForkParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            let f = s.fork(engine, p.index).await?;
            Ok(json!({ "sessionId": f.id, "text": f.text }))
        }
        method::SESSION_STATUS => {
            let p: SessionIdParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            Ok(status_meta(engine, &s).await)
        }
        method::SESSION_SIDE => side::start(engine, params).await,
        method::SESSION_PROMOTE => side::promote(engine, &client, params).await,
        method::SESSION_REVIEW => review::start(engine, params).await,
        method::SESSION_REVIEWS => review::last(engine, params),
        method::REVIEW_VERDICT => review::verdict(engine, params),
        method::MEMORY_LIST => memory::list(engine, params),
        method::MEMORY_SAVE => memory::save(engine, params),
        method::MEMORY_REMOVE => memory::remove(engine, params),
        method::SKILLS_LIST => skills::list(engine, params),
        method::SKILLS_SET => skills::set(engine, peer, params),
        method::SETTINGS => settings::get(engine),
        method::SETTINGS_SET => settings::set(engine, params),
        method::USAGE => {
            let days = params
                .get("days")
                .and_then(Value::as_u64)
                .unwrap_or(30)
                .clamp(1, 366) as u32;
            Ok(crate::usage::summary(engine.home(), days))
        }
        method::SESSION_GOAL => {
            let p: GoalParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            let cmd = match p.action.as_str() {
                "pause" => crate::session::goal::Command::Pause,
                "resume" => crate::session::goal::Command::Resume,
                "stop" => crate::session::goal::Command::Stop,
                other => {
                    return Err(RpcError::invalid_params(format!(
                        "unknown goal action {other}: pause, resume or stop"
                    )))
                }
            };
            s.goal_action(engine, &client, cmd).await?;
            Ok(json!({}))
        }
        method::SESSION_RENAME => {
            let p: RenameParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            s.rename(engine, &client, &p.title).await?;
            Ok(json!({}))
        }
        method::SESSION_REDO => {
            let p: SessionIdParams = parse(params)?;
            let s = session(engine, &p.session_id)?;
            let paths = s.redo(engine).await?;
            replay_history(&client, &s).await;
            Ok(json!({ "paths": paths }))
        }
        method::SESSION_STEERING => {
            let req: SteeringRequest = parse(params)?;
            let s = session(engine, &req.session_id)?;
            s.steer(engine, req.prompt).await?;
            Ok(json!({ "outcome": "injected" }))
        }
        method::SESSION_SET_MODE => {
            let req: SetModeRequest = parse(params)?;
            let s = session(engine, &req.session_id)?;
            s.set_mode(&req.mode_id).await?;
            client.notify(SessionNotification {
                session_id: s.id.clone(),
                update: SessionUpdate::CurrentModeUpdate {
                    current_mode_id: req.mode_id,
                },
            });
            Ok(json!({}))
        }
        method::SESSION_SET_CONFIG_OPTION => {
            let req: SetConfigOptionRequest = parse(params)?;
            let s = session(engine, &req.session_id)?;
            let value = req
                .value
                .as_str()
                .ok_or_else(|| RpcError::invalid_params("the value must be a string"))?;
            match req.config_id.as_str() {
                "model" => {
                    if let Some((p, _)) = crate::split_model(value) {
                        if engine.ready(p).is_none() {
                            return Err(RpcError::invalid_params(format!(
                                "provider `{p}` has no key; connect it first"
                            )));
                        }
                    }
                    // Stored naming its provider, so that picking another provider later does not move it.
                    s.state.lock().await.model = Some(engine.qualify_model(value));
                    // What one session picks is what codezal starts with next time.
                    engine.remember_model(value);
                }
                "mode" => s.set_mode(value).await?,
                "thinking" => {
                    let level = match value {
                        THINKING_DEFAULT => None,
                        l if crate::config::THINKING_LEVELS.contains(&l) => Some(l.to_string()),
                        other => {
                            return Err(RpcError::invalid_params(format!(
                                "unknown thinking level `{other}`; use {THINKING_DEFAULT} or {}",
                                crate::config::THINKING_LEVELS.join(", ")
                            )))
                        }
                    };
                    // What one session picks is what codezal starts with next time, as for the model.
                    engine.remember_thinking(level.as_deref());
                    s.state.lock().await.thinking = level;
                }
                other => {
                    return Err(RpcError::invalid_params(format!(
                        "unknown config option `{other}`"
                    )))
                }
            }
            Ok(json!({ "configOptions": config_options(engine, &s).await }))
        }
        method::PROVIDERS_SET => {
            let req: SetProviderRequest = parse(params)?;
            let api = ApiType::from_acp(&req.api_type).ok_or_else(|| {
                RpcError::invalid_params(format!("unsupported apiType `{}`", req.api_type))
            })?;
            let model = req
                .meta
                .as_ref()
                .and_then(|m| m.get("model"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let cfg = ProviderConfig {
                id: req.provider_id,
                api,
                base_url: req.base_url.trim_end_matches('/').to_string(),
                headers: req.headers,
                spares: Vec::new(),
            };
            engine.set_provider(cfg, model);
            Ok(json!({}))
        }
        method::PROVIDERS_LIST => {
            let providers: Vec<Value> = engine
                .list_providers()
                .into_iter()
                .map(|(id, api, base, active)| json!({"providerId": id, "apiType": api.as_acp(), "baseUrl": base, "active": active}))
                .collect();
            Ok(json!({ "providers": providers }))
        }
        method::PROVIDERS_DISABLE => {
            let id = params
                .get("providerId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("providerId is required"))?;
            engine.disable_provider(id);
            Ok(json!({}))
        }
        other => match crate::connect::handle(engine, other, &params).await {
            Some(answer) => answer,
            None => setup::handle(engine, other, &params)
                .unwrap_or_else(|| Err(RpcError::method_not_found(other))),
        },
    }
}

fn initialize() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "agentCapabilities": {
            "loadSession": true,
            "promptCapabilities": {"image": true, "audio": false, "embeddedContext": true},
            "mcpCapabilities": {"http": true, "sse": false},
            "sessionCapabilities": {"list": {}, "resume": {}, "close": {}, "delete": {}},
            "providers": {},
            "_meta": {"steering": {"supported": true}, "codezal": {"instructions": true, "question": true, "wake": true, "directTools": true}}
        },
        "agentInfo": {"name": "codezal", "title": "Codezal", "version": env!("CARGO_PKG_VERSION")},
        "authMethods": []
    })
}

/// Runs a request's work so that a panic in it still answers the client, which would otherwise wait for a
/// response that never comes. The panic itself is printed to the log by the default hook.
async fn answered<T>(work: impl Future<Output = Result<T, RpcError>>) -> Result<T, RpcError> {
    match AssertUnwindSafe(work).catch_unwind().await {
        Ok(result) => result,
        Err(_) => Err(RpcError::internal(
            "codezal failed while handling this request; the log has the details",
        )),
    }
}

fn absolute_cwd(cwd: &str) -> Result<PathBuf, RpcError> {
    let p = PathBuf::from(cwd);
    if !p.is_absolute() {
        return Err(RpcError::invalid_params("cwd must be an absolute path"));
    }
    Ok(p)
}

/// What to tell the person when lines of a session file could not be read.
fn skipped_note(lines: &[usize]) -> String {
    let shown: Vec<String> = lines.iter().take(10).map(usize::to_string).collect();
    let more = if lines.len() > 10 { ", …" } else { "" };
    format!(
        "(Codezal could not read {} line{} of this session's file (line {}{more}) and left {} out, so this \
         conversation may be missing a part. The file is kept as it was.)",
        lines.len(),
        if lines.len() == 1 { "" } else { "s" },
        shown.join(", "),
        if lines.len() == 1 { "it" } else { "them" },
    )
}

/// Sends the session's history to the client as updates, as `session/load` does; also after a rewind or redo
/// changed it, for the client to show anew.
async fn replay_history(client: &Arc<dyn Client>, s: &Session) {
    let items = s.state.lock().await.items.clone();
    for update in replay(&items, &s.registry()) {
        client.notify(SessionNotification {
            session_id: s.id.clone(),
            update,
        });
    }
    if let Some(update) = s.goal_update().await {
        client.notify(SessionNotification {
            session_id: s.id.clone(),
            update,
        });
    }
}

/// Opens a stored session for `session/load` or `session/resume`, with the lines of its file that could not be
/// read and the MCP servers that could not be connected. A session already open is reused unless a turn is
/// running in it.
async fn open_session(
    engine: &Arc<Engine>,
    req: &LoadSessionRequest,
) -> Result<(Arc<Session>, Vec<usize>, Vec<String>), RpcError> {
    // Checked first, as `session/new` does, so a malformed request leaves an open session as it was.
    let cwd = absolute_cwd(&req.cwd)?;
    let instructions = client_instructions(req.meta.as_ref())?;
    let direct_tools = client_direct_tools(req.meta.as_ref())?;
    if let Some(s) = engine.session(&req.session_id) {
        if s.is_running() {
            return Err(RpcError::invalid_request(
                "a turn is running in this session",
            ));
        }
        engine.remove_session(&s.id);
        close_mcp(&s).await;
    }
    let data = engine
        .store
        .load(&req.session_id)
        .map_err(|e| RpcError::invalid_params(format!("{e:#}")))?
        .ok_or_else(|| RpcError::resource_not_found(format!("no session {}", req.session_id)))?;
    let skipped = data.skipped_lines;
    let spent = data.spent;
    let goal = data.goal.clone();
    let side = data.side_of.is_some();
    let parent = data.parent.clone();
    // A subagent's session opened on its own keeps its agent's instructions and tools.
    let agent = data.agent.as_deref().and_then(|name| {
        crate::agents::agents(&cwd, engine.home())
            .into_iter()
            .find(|a| a.name == name)
    });
    let mut items = data.items;
    // A session that stopped while a tool ran has calls without results; providers reject that history.
    if !codezal_providers::history::close_dangling_calls(&mut items).is_empty() {
        let _ = engine.store.append(
            &req.session_id,
            &[codezal_store::Record::Replace {
                items: items.clone(),
            }],
        );
    }
    let mut s = Session::new(data.id, cwd, items, data.title, engine.default_mode());
    s.parent = parent;
    s.agent = agent;
    s.instructions = instructions;
    s.direct_tools = direct_tools;
    s.state.get_mut().spent = spent;
    s.state.get_mut().goal = goal;
    // A side chat only reads, whatever mode new sessions start in.
    if side {
        s.state.get_mut().mode = crate::config::MODE_PLAN.into();
    }
    let project_problems = apply_project(engine, &mut s);
    let s = Arc::new(s);
    // Subagents do not start subagents, even when opened on their own.
    if s.parent.is_none() {
        s.add_tool(Arc::new(SubagentTool::new(&s.cwd, engine.home())));
    }
    let (servers, mut problems) = session_servers(engine, &s.cwd, &req.mcp_servers);
    problems.extend(project_problems);
    problems.extend(connect_mcp(engine, &s, &servers).await);
    crate::subagent::narrow(&s);
    engine.insert_session(s.clone());
    Ok((s, skipped, problems))
}

/// The instructions a client gives for a session's system prompt in `_meta.codezal.instructions`; `None` when
/// there are none or they are blank. ACP has no field for them, and writing them into the working folder as an
/// `AGENTS.md` would change the user's files and reach every other program that reads that folder.
fn client_instructions(meta: Option<&Value>) -> Result<Option<String>, RpcError> {
    match meta
        .and_then(|m| m.get("codezal"))
        .and_then(|c| c.get("instructions"))
    {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(RpcError::invalid_params(
            "_meta.codezal.instructions must be a string",
        )),
    }
}

/// The minutes a client wants the provider's cache of a turn kept alive after it, in `_meta.codezal.keepCacheWarm`
/// of `session/prompt` ([`crate::session::keep_warm`]); `None` when it does not say.
fn keep_cache_warm(meta: Option<&Value>) -> Result<Option<u64>, RpcError> {
    match meta
        .and_then(|m| m.get("codezal"))
        .and_then(|c| c.get("keepCacheWarm"))
    {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| {
            RpcError::invalid_params(
                "_meta.codezal.keepCacheWarm must be a whole number of minutes",
            )
        }),
    }
}

/// Whether a client wants the turn's prompt cached for an hour, `_meta.codezal.cacheTtl` of `session/prompt`: `"1h"`,
/// or `"5m"` (the default) for five minutes ([`crate::session::keep_warm`]).
fn cache_hour(meta: Option<&Value>) -> Result<bool, RpcError> {
    match meta
        .and_then(|m| m.get("codezal"))
        .and_then(|c| c.get("cacheTtl"))
    {
        None | Some(Value::Null) => Ok(false),
        Some(Value::String(ttl)) if ttl == "5m" => Ok(false),
        Some(Value::String(ttl)) if ttl == "1h" => Ok(true),
        Some(_) => Err(RpcError::invalid_params(
            "_meta.codezal.cacheTtl must be \"5m\" or \"1h\"",
        )),
    }
}

/// The MCP tools a client wants declared in every request, in `_meta.codezal.directTools`: names or patterns (`*`
/// for any text) of full tool names, `mcp__<server>__<tool>`. The others may be held back until the model loads
/// them ([`crate::session::on_demand`]); a client knows which of its tools nearly every turn uses.
fn client_direct_tools(meta: Option<&Value>) -> Result<Vec<String>, RpcError> {
    let invalid =
        || RpcError::invalid_params("_meta.codezal.directTools must be a list of strings");
    match meta
        .and_then(|m| m.get("codezal"))
        .and_then(|c| c.get("directTools"))
    {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) => list
            .iter()
            .map(|v| v.as_str().map(str::to_string).ok_or_else(invalid))
            .collect(),
        Some(_) => Err(invalid()),
    }
}

/// Puts the MCP servers left out (from the config file, or that did not connect) and the other settings of the
/// config file left out in the response's `_meta`, where codezal's terminal UI shows them; other clients ignore
/// it, and the log has them too. They share the one list the terminal UI already reads.
/// Puts a session opened in a project in the project's mode, model and thinking level, or the thinking level picked
/// last when the project names none
/// ([`crate::config::project_settings`]), and says what of its settings was left out. A model no connected provider
/// has is left out, since every turn would fail with it.
fn apply_project(engine: &Engine, s: &mut Session) -> Vec<String> {
    let (project, mut problems) = crate::config::project_settings(&engine.config, &s.cwd);
    let st = s.state.get_mut();
    if let Some(mode) = project.default_mode {
        st.mode = mode;
    }
    if let Some(model) = project.model {
        if engine.resolve(Some(&model)).is_ok() {
            st.model = Some(engine.qualify_model(&model));
        } else {
            problems.push(format!(
                "the project's model `{model}` was left out: no connected provider offers it"
            ));
        }
    }
    // The project's level wins; otherwise the one picked last, so the level is not chosen anew for every session.
    st.thinking = project
        .thinking
        .or_else(|| crate::config::last_thinking(engine.home()));
    problems
}

fn add_problems(v: &mut Value, engine: &Engine, connect: Vec<String>) {
    let problems: Vec<String> = engine
        .config
        .config_problems
        .iter()
        .chain(&engine.config.mcp_problems)
        .cloned()
        .chain(connect)
        .collect();
    if !problems.is_empty() {
        // `_meta.codezal` is made where the state has none.
        let mut level = v;
        for key in ["_meta", "codezal"] {
            if level.is_null() {
                *level = json!({});
            }
            let Some(fields) = level.as_object_mut() else {
                return;
            };
            level = fields.entry(key).or_insert_with(|| json!({}));
        }
        if level.is_null() {
            *level = json!({});
        }
        if let Some(fields) = level.as_object_mut() {
            fields.insert("mcpProblems".to_string(), json!(problems));
        }
    }
}

/// The servers a session uses, and why some were left out: those of the config file, then those of the project's
/// `.mcp.json` once it was allowed, then those the client named. A later source naming a server an earlier one
/// has means its own, so that one wins: the project knows its tools better than a general setting, and a client
/// that names a server asks for exactly that one.
fn session_servers(
    engine: &Engine,
    cwd: &Path,
    from_client: &[McpServer],
) -> (Vec<ConfiguredMcp>, Vec<String>) {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (project, problems) = crate::project_mcp::servers(cwd, &engine.config.home, &env);
    for p in &problems {
        tracing::warn!("{p}");
    }
    // A server's options come with it, so one that replaces another does not take the other's.
    let client: Vec<ConfiguredMcp> = from_client
        .iter()
        .map(|server| ConfiguredMcp {
            server: server.clone(),
            options: Default::default(),
        })
        .collect();
    let mut servers: Vec<ConfiguredMcp> = Vec::new();
    for s in engine
        .config
        .mcp_servers
        .iter()
        .chain(&project)
        .chain(&client)
    {
        servers.retain(|have| have.name() != s.name());
        servers.push(s.clone());
    }
    (servers, problems)
}

/// Connects the session's MCP servers in parallel. A server that fails or does not answer in time is left
/// out, and said why in the returned list: one broken server should not keep the session from starting. The
/// model gets the tools a server's options allow, and, when servers have them, tools to list and read their
/// resources; their prompts become commands.
async fn connect_mcp(
    engine: &Arc<Engine>,
    s: &Arc<Session>,
    servers: &[ConfiguredMcp],
) -> Vec<String> {
    let connects = servers.iter().map(|c| async move {
        // A kept sign-in goes with the requests, renewed first when it has run out.
        let mut server = c.server.clone();
        match crate::mcp_auth::header(engine.home(), &engine.http, &server).await {
            Ok(Some(value)) => {
                if let McpServer::Http { headers, .. } = &mut server {
                    headers.push(codezal_protocol::HttpHeader {
                        name: "Authorization".into(),
                        value,
                    });
                }
            }
            Ok(None) => {}
            Err(e) => {
                let reason = format!("{e:#}");
                let p = format!("MCP server `{}` is not available: {reason}", server.name());
                return (c, Err((p, reason)), Ok(Vec::new()));
            }
        }
        let server = &server;
        let connect = async {
            let conn = Connection::connect(
                server,
                &s.cwd,
                &engine.env,
                engine.reaper.clone(),
                engine.http.clone(),
            )
            .await?;
            let tools = conn.list_tools().await;
            Ok::<_, anyhow::Error>((conn, tools))
        };
        let limit = c.options.startup_timeout.unwrap_or(MCP_CONNECT_TIMEOUT);
        let r = match tokio::time::timeout(limit, connect).await {
            Ok(Ok(r)) => Ok(r),
            Ok(Err(e)) => {
                let reason = mcp_failure(server.name(), &e);
                Err((
                    format!("MCP server `{}` is not available: {reason}", server.name()),
                    reason,
                ))
            }
            Err(_) => {
                let reason = format!("did not start within {} seconds", limit.as_secs());
                Err((format!("MCP server `{}` {reason}", server.name()), reason))
            }
        };
        // Apart from the start, so that a slow or broken list costs the prompts, not the server's tools.
        let prompts = match &r {
            Ok((conn, _)) if conn.offers("prompts") => {
                match tokio::time::timeout(MCP_LIST_TIMEOUT, conn.list_prompts()).await {
                    Ok(Ok(p)) => Ok(p),
                    Ok(Err(e)) => Err(format!("{e:#}")),
                    Err(_) => Err("it did not answer in time".into()),
                }
            }
            _ => Ok(Vec::new()),
        };
        (c, r, prompts)
    });
    let mut problems = Vec::new();
    let mut with_resources = Vec::new();
    let mut states = Vec::new();
    for (c, r, prompts) in futures::future::join_all(connects).await {
        let (conn, tools) = match r {
            Ok(r) => r,
            Err((p, reason)) => {
                tracing::warn!("{p}");
                problems.push(p);
                states.push(McpServerState {
                    name: c.name().to_string(),
                    state: "failed",
                    tools: 0,
                    error: Some(reason),
                });
                continue;
            }
        };
        let mut state = McpServerState {
            name: conn.name.clone(),
            state: "connected",
            tools: 0,
            error: None,
        };
        match tools {
            Ok(tools) => {
                let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
                for name in c.options.unmatched(&names) {
                    problems.push(format!(
                        "MCP server `{}`: `{name}` in its tool lists names none of its tools",
                        conn.name
                    ));
                }
                for def in tools {
                    if c.options.allows(&def.name) {
                        state.tools += 1;
                        s.add_tool(Arc::new(
                            McpTool::new(conn.clone(), def).with_timeout(c.options.tool_timeout),
                        ));
                    }
                }
            }
            Err(e) => {
                let p = format!(
                    "MCP server `{}`: listing its tools failed: {e:#}",
                    conn.name
                );
                tracing::warn!("{p}");
                problems.push(p);
                state.error = Some(format!("listing its tools failed: {e:#}"));
            }
        }
        states.push(state);
        match prompts {
            Ok(list) => {
                if let Ok(mut all) = s.mcp_prompts.lock() {
                    for def in list {
                        let prompt = crate::session::McpPrompt::new(conn.clone(), def);
                        // A command is made of the names' letters, so two names can give the same one; the
                        // later prompt could not be reached, so it is said rather than hidden.
                        match all.iter().find(|p| p.command == prompt.command) {
                            Some(first) => problems.push(format!(
                                "MCP server `{}`: its prompt `{}` would be /{} like `{}` of `{}`, so only that one \
                                 can be used",
                                conn.name, prompt.def.name, prompt.command, first.def.name, first.conn.name
                            )),
                            None => all.push(prompt),
                        }
                    }
                }
            }
            Err(e) => problems.push(format!(
                "MCP server `{}`: listing its prompts failed: {e}",
                conn.name
            )),
        }
        if conn.offers("resources") {
            with_resources.push(conn.clone());
        }
        s.mcp.lock().await.push(conn);
    }
    // The search stands for the servers' tools when they are many; see `on_demand`.
    if states.iter().any(|st| st.tools > 0) {
        s.add_tool(Arc::new(crate::session::on_demand::ToolSearchTool));
        s.add_tool(Arc::new(crate::session::on_demand::CallTool));
    }
    if let Ok(mut all) = s.mcp_servers.lock() {
        *all = states;
    }
    if !with_resources.is_empty() {
        s.add_tool(Arc::new(ListResources::new(with_resources.clone())));
        s.add_tool(Arc::new(ReadResource::new(with_resources)));
    }
    problems
}

/// Why a server could not be used, with what to do when it asked to be signed in to.
fn mcp_failure(name: &str, e: &anyhow::Error) -> String {
    let text = format!("{e:#}");
    if text.contains("HTTP 401") || text.contains("HTTP 403") {
        format!(
            "{text}. It wants you signed in: give its key in `headers`, or sign in with `codezal mcp login {name}`"
        )
    } else {
        text
    }
}

async fn close_mcp(s: &Session) {
    let conns: Vec<_> = s.mcp.lock().await.drain(..).collect();
    for c in conns {
        c.close().await;
    }
}

/// The model option: every model known without asking a provider, each naming its provider, so that a client
/// can switch providers by picking a model.
async fn config_options(engine: &Engine, s: &Session) -> Value {
    let active = engine.active_provider();
    let current = s
        .state
        .lock()
        .await
        .model
        .clone()
        .map(|m| match (&active, crate::split_model(&m)) {
            (Some(id), None) => crate::qualify(id, &m),
            _ => m,
        })
        .or_else(|| engine.default_model())
        .unwrap_or_default();
    let entries = engine.provider_entries();
    let ids: Vec<&str> = entries
        .iter()
        .map(|e| e.id.as_str())
        .filter(|id| engine.connected(id))
        .collect();
    let mut options: Vec<Value> = Vec::new();
    for id in &ids {
        let name = entries
            .iter()
            .find(|e| e.id == *id)
            .map(|e| e.name.as_str())
            .unwrap_or(id);
        for m in engine.known_models(id) {
            let label = if ids.len() > 1 {
                format!("{m} · {name}")
            } else {
                m.clone()
            };
            options.push(json!({"value": crate::qualify(id, &m), "name": label}));
        }
    }
    if !current.is_empty() && !options.iter().any(|o| o["value"] == current.as_str()) {
        let label = crate::split_model(&current).map_or(current.as_str(), |(_, m)| m);
        options.insert(0, json!({"value": current, "name": label}));
    }
    // The thought_level category is how a client finds where to set how hard the model thinks.
    let thinking = s.state.lock().await.thinking.clone();
    let mut levels = vec![json!({"value": THINKING_DEFAULT, "name": "Default"})];
    levels.extend(
        crate::config::THINKING_LEVELS
            .iter()
            .map(|l| json!({"value": l, "name": l})),
    );
    json!([{
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": current,
        "options": options
    }, {
        "id": "thinking",
        "name": "Thinking",
        "category": "thought_level",
        "type": "select",
        "currentValue": thinking.as_deref().unwrap_or(THINKING_DEFAULT),
        "options": levels
    }])
}

/// The thinking choice that leaves it to the config's `thinking`, or to the model when that is not set.
const THINKING_DEFAULT: &str = "default";

/// What a client's status view shows of a session: the instruction files its system prompt holds, read anew so
/// one written since the session opened is listed, and how its MCP servers came up. The files are looked for and
/// read off the async threads, so a slow disk holds up only this answer.
async fn status_meta(engine: &Engine, s: &Session) -> Value {
    let (cwd, home) = (s.cwd.clone(), engine.home().to_path_buf());
    let instruction_files: Vec<String> =
        tokio::task::spawn_blocking(move || crate::prompt::instruction_files(&cwd, &home))
            .await
            .unwrap_or_default()
            .iter()
            .map(|p| p.display().to_string())
            .collect();
    let mcp_servers = s
        .mcp_servers
        .lock()
        .map(|all| all.clone())
        .unwrap_or_default();
    json!({"instructionFiles": instruction_files, "mcpServers": mcp_servers})
}

/// A session's modes and options, and in `_meta.codezal` [`status_meta`] as it is when the session is opened;
/// [`method::SESSION_STATUS`] gives it again later.
async fn session_state(engine: &Engine, s: &Session) -> Value {
    let mode = s.state.lock().await.mode.clone();
    let mut modes = vec![
        json!({"id": MODE_FULL_ACCESS, "name": "Full access", "description": "Run tools without asking"}),
    ];
    // Offered only where commands can be sandboxed.
    if codezal_exec::Sandbox::available() {
        modes.push(json!({"id": MODE_SANDBOX, "name": "Sandbox", "description": "Run commands without asking, in a sandbox that writes only in the project; ask about the rest"}));
    }
    modes.extend([
        json!({"id": MODE_AUTO, "name": "Auto", "description": "Let a reviewer model allow safe steps; ask about the rest"}),
        json!({"id": MODE_ASK, "name": "Ask", "description": "Ask before running commands, editing files or calling MCP tools"}),
        json!({"id": MODE_PLAN, "name": "Plan", "description": "Look around and propose a plan without changing anything"}),
    ]);
    json!({
        "_meta": {"codezal": status_meta(engine, s).await},
        "modes": {
            "currentModeId": mode,
            "availableModes": modes
        },
        "configOptions": config_options(engine, s).await
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_asks_for_an_hour_of_cache_by_its_meta() {
        let meta = |ttl: Value| Some(json!({ "codezal": { "cacheTtl": ttl } }));
        assert!(!cache_hour(None).unwrap());
        assert!(!cache_hour(meta(json!("5m")).as_ref()).unwrap());
        assert!(cache_hour(meta(json!("1h")).as_ref()).unwrap());
        assert!(cache_hour(meta(json!("2h")).as_ref()).is_err());
        assert!(cache_hour(meta(json!(60)).as_ref()).is_err());
    }

    #[tokio::test]
    async fn a_request_that_panics_still_gets_an_answer() {
        let ok: Result<u8, RpcError> = answered(async { Ok(1) }).await;
        assert_eq!(ok.unwrap(), 1);
        let failed: Result<u8, RpcError> = answered(async { panic!("a bug") }).await;
        assert_eq!(failed.unwrap_err().code, -32603);
    }

    #[tokio::test]
    async fn status_lists_an_instruction_file_written_after_the_session_opened() {
        let (home, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let engine = Engine::new(crate::Config::for_tests(home.path()), None).unwrap();
        let s = Session::new(
            "s".into(),
            dir.path().to_path_buf(),
            vec![],
            None,
            MODE_ASK.into(),
        );
        *s.mcp_servers.lock().unwrap() = vec![McpServerState {
            name: "docs".into(),
            state: "connected",
            tools: 2,
            error: None,
        }];
        let agents = dir.path().join("AGENTS.md").display().to_string();
        let listed = |v: &Value| {
            v["instructionFiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f.as_str() == Some(agents.as_str()))
        };
        let before = status_meta(&engine, &s).await;
        assert!(!listed(&before), "{before}");
        assert_eq!(before["mcpServers"][0]["name"], "docs");
        assert_eq!(before["mcpServers"][0]["tools"], 2);
        // As /init would write it, after the session opened.
        std::fs::write(&agents, "# Notes\n\nRun the tests with make test.\n").unwrap();
        let after = status_meta(&engine, &s).await;
        assert!(listed(&after), "{after}");
    }

    #[test]
    fn a_client_gives_instructions_in_meta() {
        let meta = |v: Value| json!({ "codezal": { "instructions": v } });
        assert_eq!(
            client_instructions(Some(&meta(json!("Answer in Turkish.")))).unwrap(),
            Some("Answer in Turkish.".to_string())
        );
        assert_eq!(
            client_instructions(Some(&meta(json!("  \n")))).unwrap(),
            None
        );
        assert_eq!(client_instructions(Some(&meta(Value::Null))).unwrap(), None);
        assert_eq!(
            client_instructions(Some(&json!({ "other": 1 }))).unwrap(),
            None
        );
        assert_eq!(client_instructions(None).unwrap(), None);
        assert!(client_instructions(Some(&meta(json!(["a"])))).is_err());
        assert_eq!(
            initialize()["agentCapabilities"]["_meta"]["codezal"]["instructions"],
            json!(true)
        );
    }

    #[test]
    fn the_client_says_how_questions_reach_it() {
        assert_eq!(asking(&Value::Null), Asking::Permission);
        assert_eq!(asking(&json!({"fs": {}})), Asking::Permission);
        assert_eq!(
            asking(&json!({"_meta": {"codezal": {"question": true}}})),
            Asking::Questions
        );
        assert_eq!(
            asking(&json!({"_meta": {"codezal": {"question": true, "interactive": false}}})),
            Asking::Nobody
        );
    }

    #[test]
    fn a_relative_cwd_is_refused() {
        assert!(absolute_cwd("work").is_err());
        assert!(absolute_cwd("").is_err());
        let absolute = if cfg!(windows) { r"C:\work" } else { "/work" };
        assert!(absolute_cwd(absolute).is_ok());
    }
}
