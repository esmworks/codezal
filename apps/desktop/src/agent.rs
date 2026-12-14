//! The agent, `codezal acp`, run as a child process and talked to over ACP, the way the terminal UI talks to it.
//!
//! The ACP client needs tokio, and the window runs on its own loop, so the agent lives on a runtime of its own.
//! The window sends it [`Ask`]s; what comes back waits in an inbox, and the window is woken to read it.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use codezal_client::{AcpClient, Event, Launch};
use codezal_protocol::{
    JobsResult, QuestionRequest, QuestionResponse, RequestPermissionRequest,
    RequestPermissionResponse, RpcError, SessionNotification, SessionUpdate, method,
};
use rune::Waker;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::fold::Ended;

/// What the window asks of the agent.
pub enum Ask {
    New {
        cwd: String,
    },
    Load {
        session: String,
        cwd: String,
    },
    /// Opens a session for the home screen ahead of its first message, so its choices can be shown and set.
    Prepare {
        cwd: String,
    },
    /// The models of the connected providers, each with what codezal knows of it.
    Models,
    /// How much of its plan `provider` (the one in use without it) still allows.
    Quota {
        provider: Option<String>,
    },
    /// Sets one of a session's options (`model`, `thinking`, `mode`).
    Configure {
        session: String,
        config: String,
        value: String,
    },
    List,
    Prompt {
        session: String,
        text: String,
        /// Pictures that go out after the words.
        images: Vec<opencode_kit::model::Attachment>,
        /// The chat's folder, kept before and after the turn to list the files it changed; none for a side
        /// chat, which shares its chat's folder and turn.
        cwd: Option<String>,
    },
    /// Adds a message to the turn running in `session`; `shown` is where the timeline shows it.
    Steer {
        session: String,
        text: String,
        images: Vec<opencode_kit::model::Attachment>,
        shown: String,
    },
    Cancel {
        session: String,
    },
    Close {
        session: String,
    },
    /// The commands the session runs in the background, and its alarm.
    Jobs {
        session: String,
    },
    StopJob {
        session: String,
        id: String,
    },
    StopSubagent {
        session: String,
        call: String,
    },
    CancelAlarm {
        session: String,
    },
    /// Starts the side chat of a session.
    Side {
        session: String,
    },
    /// Makes a side chat a chat of its own with `title`, to be opened.
    Promote {
        session: String,
        cwd: String,
        title: String,
    },
    /// Pauses, resumes or stops the session's goal (`/goal`).
    Goal {
        session: String,
        action: String,
    },
    /// Has what the chat's last turns changed reviewed out of sight.
    Review {
        session: String,
    },
    /// The chat's last review, kept by the agent.
    Reviews {
        session: String,
    },
    /// Marks a review's finding real or a false positive.
    Verdict {
        session: String,
        finding: String,
        verdict: String,
    },
    /// Names a chat. One not open in the window is opened for it and closed again, as the agent renames only
    /// open sessions.
    Rename {
        session: String,
        cwd: String,
        title: String,
        open: bool,
    },
    /// Deletes a stored chat for good.
    Delete {
        session: String,
    },
    /// Puts a stored chat in the archive, or takes it back out.
    Archive {
        session: String,
        archived: bool,
    },
    /// The person's messages the session can go back to or branch from, by their place in its history.
    Checkpoints {
        session: String,
    },
    /// Goes back to the person's message at `index`: the history is cut before it, and the files are left as
    /// they are. The agent replays what is left before it answers.
    Rewind {
        session: String,
        index: usize,
    },
    /// Starts a new chat with the conversation before the person's message `at`.
    Fork {
        session: String,
        at: At,
        cwd: String,
    },
    /// The work of the subagent whose own session is `sub`, run by `call`.
    /// One of the settings screen's calls.
    Settings(crate::settings::calls::Call),
    History {
        session: String,
        sub: String,
        call: String,
    },
}

impl Ask {
    /// The session it is about, which says the agent it goes to; none for what is asked of Codezal's own agent
    /// or of the agent a new chat starts on.
    pub fn session(&self) -> Option<&str> {
        match self {
            Ask::Load { session, .. }
            | Ask::Configure { session, .. }
            | Ask::Prompt { session, .. }
            | Ask::Steer { session, .. }
            | Ask::Cancel { session }
            | Ask::Close { session }
            | Ask::Jobs { session }
            | Ask::StopJob { session, .. }
            | Ask::StopSubagent { session, .. }
            | Ask::CancelAlarm { session }
            | Ask::Goal { session, .. }
            | Ask::Review { session }
            | Ask::Reviews { session }
            | Ask::Verdict { session, .. }
            | Ask::Side { session }
            | Ask::Promote { session, .. }
            | Ask::Rename { session, .. }
            | Ask::Delete { session }
            | Ask::Archive { session, .. }
            | Ask::Checkpoints { session }
            | Ask::Rewind { session, .. }
            | Ask::Fork { session, .. }
            | Ask::History { session, .. } => Some(session),
            Ask::New { .. }
            | Ask::Prepare { .. }
            | Ask::Models
            | Ask::Quota { .. }
            | Ask::List
            | Ask::Settings(_) => None,
        }
    }

    /// Whether it is for Codezal's own agent whatever chat is shown: the list of chats, the providers' models, the
    /// plan and the settings are Codezal's.
    pub fn codezal_only(&self) -> bool {
        matches!(
            self,
            Ask::Models | Ask::Quota { .. } | Ask::List | Ask::Settings(_)
        )
    }
}

/// A message of the person's to branch at: by its place in the history Codezal's agent keeps, or by the cursor
/// another agent announced before it; or the end of Codezal's history, to branch after the last reply.
#[derive(Debug, Clone, PartialEq)]
pub enum At {
    Index(usize),
    Cursor(String),
    End,
}

/// What the agent sent back, in the order it came.
pub enum Incoming {
    /// The agent is running and has answered `initialize`, describing itself.
    Ready(codezal_client::Peer),
    /// The agent could not be started, or its output ended.
    Gone(String),
    Update(SessionNotification),
    /// News for an idle session started a turn in it.
    Woken {
        session: String,
    },
    /// A session was opened; a loaded one has replayed its history by now. `state` holds its modes and options.
    Opened {
        session: String,
        cwd: String,
        state: Value,
    },
    /// The session opened ahead for the home screen, or why it could not be.
    Prepared {
        cwd: String,
        result: Result<(String, Value), String>,
    },
    /// The answer to [`Ask::Models`].
    Models(Result<Value, String>),
    /// The answer to [`Ask::Quota`].
    Quota {
        provider: Option<String>,
        result: Result<Value, String>,
    },
    /// An option was set, or why not; a set one comes with the session's options as they are now.
    Configured {
        session: String,
        config: String,
        value: String,
        result: Result<Value, String>,
    },
    Failed(String),
    Ended {
        session: String,
        how: Ended,
        /// What the turn used, as the agent counts it; none when it says nothing.
        usage: Option<codezal_protocol::Usage>,
        /// The files the turn changed that its edit tools did not tell of, as the list under it draws them.
        found: Vec<Value>,
    },
    /// The answer to [`Ask::Steer`], with the message it was for.
    Steered {
        session: String,
        held: crate::steer::Held,
        shown: String,
        result: Result<(), String>,
    },
    Sessions(Vec<Value>),
    /// The answer to one of the settings screen's calls.
    Settings(crate::settings::calls::Answer),
    /// A chat was renamed or deleted: the list is to be read again.
    Changed,
    /// Renaming or deleting a chat failed, and why; nothing else is affected.
    Refused(String),
    Jobs {
        session: String,
        result: Result<JobsResult, String>,
    },
    History {
        session: String,
        call: String,
        updates: Vec<SessionUpdate>,
    },
    /// The answer to [`Ask::Checkpoints`].
    Checkpoints {
        session: String,
        result: Result<Value, String>,
    },
    /// The answer to [`Ask::Rewind`]: the message gone back to, to send again or change.
    Rewound {
        session: String,
        result: Result<Value, String>,
    },
    /// The answer to [`Ask::Fork`]: the new chat and the message branched at.
    Forked {
        cwd: String,
        result: Result<Value, String>,
    },
    /// The answer to [`Ask::Side`]: the side chat's session.
    SideStarted {
        parent: String,
        result: Result<String, String>,
    },
    /// The answer to [`Ask::Review`] (`fresh`) or [`Ask::Reviews`].
    Reviewed {
        session: String,
        fresh: bool,
        result: Result<Value, String>,
    },
    /// A side chat was made a chat of its own.
    Promoted {
        session: String,
        cwd: String,
    },
    Permission {
        request: RequestPermissionRequest,
        reply: oneshot::Sender<RequestPermissionResponse>,
    },
    Question {
        request: QuestionRequest,
        reply: oneshot::Sender<QuestionResponse>,
    },
}

pub type Inbox = Arc<Mutex<VecDeque<Incoming>>>;

pub struct Agent {
    asks: mpsc::UnboundedSender<Ask>,
    inbox: Inbox,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for Agent {
    /// An agent let go of, as when another is picked, stops without the window waiting on it: its tasks are
    /// dropped, and the agent's process with them.
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

impl Agent {
    /// Starts `exe acp` on a runtime of its own; `wake` is called whenever something lands in the inbox.
    pub fn start(launch: Result<Launch, String>, wake: Waker) -> Agent {
        let inbox: Inbox = Arc::default();
        let (asks, rx) = mpsc::unbounded_channel();
        let post = Post {
            inbox: inbox.clone(),
            wake,
        };
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
        {
            Ok(rt) => {
                rt.spawn(run(launch, rx, post));
                Some(rt)
            }
            // Without a runtime the agent cannot run; the window shows it as gone, as for any other failed start.
            Err(e) => {
                post.send(Incoming::Gone(format!("no runtime for the agent: {e}")));
                None
            }
        };
        Agent {
            asks,
            inbox,
            runtime,
        }
    }

    pub fn ask(&self, ask: Ask) {
        let _ = self.asks.send(ask);
    }

    pub fn drain(&self) -> Vec<Incoming> {
        self.inbox
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
}

#[derive(Clone)]
struct Post {
    inbox: Inbox,
    wake: Waker,
}

impl Post {
    fn send(&self, m: Incoming) {
        if let Ok(mut q) = self.inbox.lock() {
            q.push_back(m);
        }
        (self.wake)();
    }
}

pub fn log_file() -> PathBuf {
    std::env::temp_dir().join("codezal-desktop-agent.log")
}

/// Where `launch`'s stderr goes: another agent writes a log of its own name beside Codezal's.
fn log_for(launch: &Launch) -> PathBuf {
    match &launch.name {
        None => log_file(),
        Some(name) => std::env::temp_dir().join(format!("codezal-desktop-agent-{name}.log")),
    }
}

/// How long another agent has to answer `initialize`: it may fetch itself on its first start.
const FOREIGN_START: std::time::Duration = std::time::Duration::from_secs(120);

/// Whether the agent is told that the window reads terminals (see [`codezal_client::Draws`]): Claude Code's,
/// whose commands then come as terminals that stay open while one runs in the background, as the window was seen to
/// read them. Another agent may word them otherwise, or never end one, which would keep its chat open for nothing.
fn reads_terminals(launch: &Launch) -> bool {
    launch.command_line().contains("claude-agent-acp")
}

async fn run(launch: Result<Launch, String>, mut asks: mpsc::UnboundedReceiver<Ask>, post: Post) {
    let launch = match launch {
        Ok(l) => l,
        Err(why) => return post.send(Incoming::Gone(why)),
    };
    let log = log_for(&launch);
    let (client, mut events) = match AcpClient::start(&launch, Some(&log)).await {
        Ok(c) => c,
        Err(e) => return post.send(Incoming::Gone(format!("{e:#}"))),
    };
    if launch.is_codezal() {
        let draws = codezal_client::Draws {
            pictures: true,
            ..Default::default()
        };
        if let Err(e) = client.initialize_with(true, draws).await {
            return post.send(Incoming::Gone(e.message));
        }
    } else {
        let failed = match tokio::time::timeout(
            FOREIGN_START,
            client.initialize_with(
                true,
                codezal_client::Draws {
                    terminals: reads_terminals(&launch),
                    ..Default::default()
                },
            ),
        )
        .await
        {
            Ok(Ok(_)) => None,
            Ok(Err(e)) => Some(e.to_string()),
            Err(_) => Some(format!("no answer within {} s", FOREIGN_START.as_secs())),
        };
        if let Some(why) = failed {
            client.shutdown().await;
            return post.send(Incoming::Gone(format!(
                "`{}` did not start as an ACP agent ({why}); its output is in {}",
                launch.command_line(),
                log.display()
            )));
        }
        // Its sessions open with Codezal's memory, so a chat keeps the same notes whichever agent it runs on.
        client.share_memory(crate::agents::codezal());
    }
    let peer = client.peer().cloned().unwrap_or_default();
    post.send(Incoming::Ready(peer));
    // Answers come back here rather than to the inbox: an answer is read after every update the agent sent
    // before it, but those may still wait in `events`, and a turn's end posted ahead of its last chunks would
    // leave them a reply of their own.
    let (done_tx, mut done) = mpsc::unbounded_channel::<Incoming>();
    loop {
        tokio::select! {
            ask = asks.recv() => match ask {
                Some(ask) => {
                    let (client, done_tx) = (client.clone(), done_tx.clone());
                    tokio::spawn(async move {
                        if let Some(m) = answer(&client, ask).await {
                            let _ = done_tx.send(m);
                        }
                    });
                }
                // The window is gone: stop the agent and its commands.
                None => {
                    client.shutdown().await;
                    return;
                }
            },
            Some(m) = done.recv() => {
                while let Ok(e) = events.try_recv() {
                    if !forward(e, &client, &post, &done_tx) {
                        return;
                    }
                }
                post.send(m);
            }
            event = events.recv() => match event {
                Some(e) => {
                    if !forward(e, &client, &post, &done_tx) {
                        return;
                    }
                }
                None => return post.send(Incoming::Gone(gone())),
            },
        }
    }
}

fn gone() -> String {
    format!("the agent stopped; its log is {}", log_file().display())
}

/// Hands one event to the window; false once the agent has stopped.
fn forward(
    e: Event,
    client: &Arc<AcpClient>,
    post: &Post,
    done: &mpsc::UnboundedSender<Incoming>,
) -> bool {
    match e {
        Event::Update(n) => {
            crate::turn_files::saw(&n);
            post.send(Incoming::Update(n))
        }
        Event::Permission { request, reply } => post.send(Incoming::Permission { request, reply }),
        Event::Question { request, reply } => post.send(Incoming::Question { request, reply }),
        // News for an idle session starts a turn for it at once, as the terminal UI does when it is idle.
        Event::Wakeup { session_id } => {
            post.send(Incoming::Woken {
                session: session_id.clone(),
            });
            let (client, done) = (client.clone(), done.clone());
            tokio::spawn(async move {
                let r = client
                    .request(method::SESSION_WAKE, json!({ "sessionId": session_id }))
                    .await;
                let _ = done.send(Incoming::Ended {
                    session: session_id,
                    usage: usage(&r),
                    how: ended(&client, r),
                    found: Vec::new(),
                });
            });
        }
        Event::Closed => {
            post.send(Incoming::Gone(gone()));
            return false;
        }
    }
    true
}

async fn answer(client: &AcpClient, ask: Ask) -> Option<Incoming> {
    Some(match ask {
        Ask::New { cwd } => {
            match client
                .request(method::SESSION_NEW, json!({ "cwd": cwd, "mcpServers": [] }))
                .await
            {
                Ok(v) => match v.get("sessionId").and_then(Value::as_str) {
                    Some(id) => Incoming::Opened {
                        session: id.to_owned(),
                        cwd,
                        state: v,
                    },
                    None => Incoming::Failed("session/new gave no session id".into()),
                },
                Err(e) => Incoming::Failed(client.failure_text(&e)),
            }
        }
        Ask::Prepare { cwd } => {
            let r = client
                .request(method::SESSION_NEW, json!({ "cwd": cwd, "mcpServers": [] }))
                .await;
            let result = match r {
                Ok(v) => match v.get("sessionId").and_then(Value::as_str) {
                    Some(id) => Ok((id.to_owned(), v)),
                    None => Err("session/new gave no session id".into()),
                },
                Err(e) => Err(client.failure_text(&e)),
            };
            Incoming::Prepared { cwd, result }
        }
        Ask::Models => Incoming::Models(
            client
                .request(method::MODELS, json!({}))
                .await
                .map_err(|e| e.message),
        ),
        Ask::Quota { provider } => {
            let params = match &provider {
                Some(id) => json!({ "providerId": id }),
                None => json!({}),
            };
            let result = client
                .request(method::QUOTA, params)
                .await
                .map_err(|e| e.message);
            Incoming::Quota { provider, result }
        }
        Ask::Configure {
            session,
            config,
            value,
        } => {
            let result = client
                .request(
                    method::SESSION_SET_CONFIG_OPTION,
                    json!({ "sessionId": session, "configId": config, "value": value }),
                )
                .await
                .map_err(|e| e.message);
            Incoming::Configured {
                session,
                config,
                value,
                result,
            }
        }
        Ask::Load { session, cwd } => {
            let r = client
                .request(
                    method::SESSION_LOAD,
                    json!({ "sessionId": session, "cwd": cwd, "mcpServers": [] }),
                )
                .await;
            match r {
                Ok(v) => Incoming::Opened {
                    session,
                    cwd,
                    state: v,
                },
                Err(e) => Incoming::Failed(e.message),
            }
        }
        Ask::List => match client.request(method::SESSION_LIST, json!({})).await {
            Ok(v) => Incoming::Sessions(
                v.get("sessions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            ),
            Err(e) => Incoming::Failed(e.message),
        },
        Ask::Prompt {
            session,
            text,
            images,
            cwd,
        } => {
            let prompt = crate::attach::prompt(&text, &images);
            let watch = match &cwd {
                Some(cwd) => crate::turn_files::begin(&session, cwd).await,
                None => None,
            };
            let r = client
                .request(
                    method::SESSION_PROMPT,
                    json!({ "sessionId": session, "prompt": prompt }),
                )
                .await;
            let found = match watch {
                Some(w) => crate::turn_files::finish(w).await,
                None => Vec::new(),
            };
            Incoming::Ended {
                session,
                usage: usage(&r),
                how: ended(client, r),
                found,
            }
        }
        Ask::Steer {
            session,
            text,
            images,
            shown,
        } => {
            let prompt = crate::attach::prompt(&text, &images);
            let r = client
                .request(
                    method::SESSION_STEERING,
                    json!({ "sessionId": session, "prompt": prompt }),
                )
                .await;
            Incoming::Steered {
                session,
                held: crate::steer::Held { text, images },
                shown,
                result: r.map(|_| ()).map_err(|e| {
                    crate::steer::refusal(&e).unwrap_or_else(|| client.failure_text(&e))
                }),
            }
        }
        Ask::Cancel { session } => {
            client.cancel(&session);
            return None;
        }
        // A session left is closed in the agent too, so news for it no longer starts turns nobody sees.
        Ask::Close { session } => {
            let _ = client
                .request(method::SESSION_CLOSE, json!({ "sessionId": session }))
                .await;
            return None;
        }
        Ask::Rename {
            session,
            cwd,
            title,
            open,
        } => {
            if !open {
                // Its history comes back as updates for a session the window does not show, which it leaves be.
                let r = client
                    .request(
                        method::SESSION_LOAD,
                        json!({ "sessionId": session, "cwd": cwd, "mcpServers": [] }),
                    )
                    .await;
                if let Err(e) = r {
                    return Some(Incoming::Refused(e.message));
                }
            }
            let r = client
                .request(
                    method::SESSION_RENAME,
                    json!({ "sessionId": session, "title": title }),
                )
                .await;
            if !open {
                let _ = client
                    .request(method::SESSION_CLOSE, json!({ "sessionId": session }))
                    .await;
            }
            match r {
                Ok(_) => Incoming::Changed,
                Err(e) => Incoming::Refused(e.message),
            }
        }
        Ask::Checkpoints { session } => {
            let result = client
                .request(method::SESSION_CHECKPOINTS, json!({ "sessionId": session }))
                .await
                .map_err(|e| e.message);
            Incoming::Checkpoints { session, result }
        }
        Ask::Rewind { session, index } => {
            let result = client
                .request(
                    method::SESSION_REWIND,
                    json!({ "sessionId": session, "index": index, "files": false }),
                )
                .await
                .map_err(|e| e.message);
            Incoming::Rewound { session, result }
        }
        Ask::Fork { session, at, cwd } => {
            let (name, params) = match at {
                At::Index(index) => (
                    method::SESSION_FORK,
                    json!({ "sessionId": session, "index": index }),
                ),
                At::End => (method::SESSION_FORK, json!({ "sessionId": session })),
                At::Cursor(cursor) => (
                    method::SESSION_FORK_AT_CURSOR,
                    json!({ "sessionId": session, "cursorId": cursor, "cwd": cwd, "mcpServers": [] }),
                ),
            };
            let result = client.request(name, params).await.map_err(|e| e.message);
            Incoming::Forked { cwd, result }
        }
        Ask::Delete { session } => {
            match client
                .request(method::SESSION_DELETE, json!({ "sessionId": session }))
                .await
            {
                Ok(_) => {
                    crate::turn_files::forget(&session);
                    Incoming::Changed
                }
                Err(e) => Incoming::Refused(e.message),
            }
        }
        Ask::Archive { session, archived } => {
            match client
                .request(
                    method::SESSION_ARCHIVE,
                    json!({ "sessionId": session, "archived": archived }),
                )
                .await
            {
                Ok(_) => Incoming::Changed,
                Err(e) => Incoming::Refused(e.message),
            }
        }
        Ask::Jobs { session } => {
            let r = client
                .request(method::SESSION_JOBS, json!({ "sessionId": session }))
                .await;
            let result = r
                .map_err(|e| e.message)
                .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()));
            Incoming::Jobs { session, result }
        }
        Ask::StopJob { session, id } => {
            let _ = client
                .request(
                    method::SESSION_STOP_JOB,
                    json!({ "sessionId": session, "id": id }),
                )
                .await;
            return None;
        }
        Ask::StopSubagent { session, call } => {
            let _ = client
                .request(
                    method::SESSION_STOP_SUBAGENT,
                    json!({ "sessionId": session, "toolCallId": call }),
                )
                .await;
            return None;
        }
        Ask::CancelAlarm { session } => {
            let _ = client
                .request(
                    method::SESSION_CANCEL_ALARM,
                    json!({ "sessionId": session }),
                )
                .await;
            return None;
        }
        Ask::Side { session } => {
            let r = client
                .request(method::SESSION_SIDE, json!({ "sessionId": session }))
                .await;
            Incoming::SideStarted {
                parent: session,
                result: r.map_err(|e| client.failure_text(&e)).and_then(|v| {
                    v.get("sessionId")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or_else(|| "no side chat".to_owned())
                }),
            }
        }
        Ask::Promote {
            session,
            cwd,
            title,
        } => {
            let r = client
                .request(method::SESSION_PROMOTE, json!({ "sessionId": session }))
                .await;
            if let Err(e) = r {
                return Some(Incoming::Refused(e.message));
            }
            let _ = client
                .request(
                    method::SESSION_RENAME,
                    json!({ "sessionId": session, "title": title }),
                )
                .await;
            Incoming::Promoted { session, cwd }
        }
        Ask::Goal { session, action } => {
            let r = client
                .request(
                    method::SESSION_GOAL,
                    json!({ "sessionId": session, "action": action }),
                )
                .await;
            return r.err().map(|e| Incoming::Refused(e.message));
        }
        Ask::Review { session } => {
            let r = client
                .request(method::SESSION_REVIEW, json!({ "sessionId": session }))
                .await;
            Incoming::Reviewed {
                session,
                fresh: true,
                result: r.map_err(|e| client.failure_text(&e)),
            }
        }
        Ask::Reviews { session } => {
            let r = client
                .request(method::SESSION_REVIEWS, json!({ "sessionId": session }))
                .await;
            Incoming::Reviewed {
                session,
                fresh: false,
                result: r.map_err(|e| client.failure_text(&e)),
            }
        }
        Ask::Verdict {
            session,
            finding,
            verdict,
        } => {
            let r = client
                .request(
                    method::REVIEW_VERDICT,
                    json!({ "sessionId": session, "findingId": finding, "verdict": verdict }),
                )
                .await;
            return r.err().map(|e| Incoming::Refused(e.message));
        }
        Ask::Settings(call) => {
            Incoming::Settings(crate::settings::calls::answer(client, call).await)
        }
        Ask::History { session, sub, call } => {
            let r = client
                .request(
                    method::SESSION_HISTORY,
                    json!({ "sessionId": session, "subagentId": sub }),
                )
                .await;
            let updates = r
                .ok()
                .and_then(|v| serde_json::from_value(v.get("updates")?.clone()).ok())
                .unwrap_or_default();
            Incoming::History {
                session,
                call,
                updates,
            }
        }
    })
}

/// How a turn ended, from the answer to the request that ran it.
/// The tokens a turn used, from its answer.
fn usage(r: &Result<Value, RpcError>) -> Option<codezal_protocol::Usage> {
    let v = r.as_ref().ok()?.get("usage")?;
    serde_json::from_value(v.clone()).ok()
}

fn ended(client: &AcpClient, r: Result<Value, RpcError>) -> Ended {
    match r {
        Ok(v) if v.get("stopReason").is_some_and(|r| r == "cancelled") => Ended::Stopped,
        Ok(_) => Ended::Done,
        Err(e) => Ended::Failed(client.failure_text(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_code_s_agent_is_told_of_terminals() {
        let named = |program: &str, args: &[&str]| Launch {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: Vec::new(),
            name: Some("x".into()),
        };
        assert!(reads_terminals(&named("claude-agent-acp", &[])));
        assert!(reads_terminals(&named(
            "npx",
            &["-y", "@agentclientprotocol/claude-agent-acp"]
        )));
        assert!(!reads_terminals(&named("codex-acp", &[])));
    }
}
