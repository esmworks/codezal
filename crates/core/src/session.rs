//! A session and its turns.
//!
//! A turn appends the user's message, then alternates model calls and tool runs until the model answers without
//! calling a tool. History rules that providers enforce are kept here: all tool calls of one response come
//! first, then one result for each, with nothing in between; a call that never ran gets a synthetic result.
//!
//! Cancelling stops the model stream and the running tool at once and ends the turn with `cancelled`.
//! Steering (`_session/steering`) cuts the model's current response: the text so far is kept, calls the model had
//! not finished are dropped, the user's message is appended and the model is called again. While tools run or a
//! permission question is open, a steering message waits and goes in right after the tool results.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex as StdMutex, OnceLock};

use codezal_protocol::{
    ContentBlock, Cost, PromptResponse, RpcError, SessionNotification, SessionUpdate, StopReason,
    Usage,
};
use codezal_providers::{
    FinishReason, Item, ModelEvent, ModelRequest, Part, Provider, ProviderError, ToolSpec,
};
use codezal_store::Record;
use codezal_tools::command::Rule;
use codezal_tools::{Registry, Tool};
use futures::StreamExt;
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_util::sync::CancellationToken;

use crate::config::{MODE_ASK, MODE_AUTO, MODE_FULL_ACCESS, MODE_PLAN, MODE_SANDBOX};
use crate::convert::title_from;
use crate::prices::Tokens;
use crate::snapshot::Snapshots;
use crate::{Client, Engine};

pub(crate) mod advisor;
mod auto;
mod calls;
mod checkpoints;
mod compaction;
pub mod goal;
mod guard;
mod hooks;
pub(crate) mod keep_warm;
mod mcp_prompts;
pub(crate) mod on_demand;
mod permission;
mod title;
pub(crate) mod wake;
pub use checkpoints::{Checkpoint, Forked, Redo, Rewound};
use compaction::{context_estimate, Why};
pub use mcp_prompts::{McpPrompt, McpServerState};

/// A steering message waiting to go into the turn; `ack` is answered once it is in the history.
pub struct Steer {
    parts: Vec<Part>,
    ack: oneshot::Sender<()>,
}

/// A reserved turn: its cancel token and the receiving end of its steering queue.
pub struct TurnStart {
    cancel: CancellationToken,
    rx: mpsc::UnboundedReceiver<Steer>,
}

struct TurnCtl {
    cancel: CancellationToken,
    steer: mpsc::UnboundedSender<Steer>,
    /// Set for a turn that may not change files (`/review`): edits are refused as in plan mode, without the
    /// session's mode changing. It goes with the turn, so it ends however the turn ends.
    read_only: bool,
}

pub struct State {
    pub items: Vec<Item>,
    pub title: Option<String>,
    pub model: Option<String>,
    /// How hard the model thinks in this session, one of [`crate::config::THINKING_LEVELS`]; None leaves it to the
    /// config. A client sets it per session, as it does the model.
    pub thinking: Option<String>,
    pub mode: String,
    /// Tools the user allowed for the rest of the session.
    pub always_allow: HashSet<String>,
    /// Shell commands the user allowed for the rest of the session, by their first words.
    pub allowed_commands: Vec<Rule>,
    /// Folders outside the working one the user allowed for the rest of the session.
    pub allowed_folders: Vec<PathBuf>,
    /// Sites web_fetch may read for the rest of the session, as `codezal_tools::fetch::site` names them.
    pub allowed_sites: Vec<String>,
    /// Tokens of the last model call (input plus output), which is what the next call starts from; 0 when no
    /// call has been made since the session was opened or compacted.
    pub context_tokens: u64,
    /// How many items of the history `context_tokens` covers; items after them (tool results, mostly) are not
    /// counted by any call yet.
    pub context_len: usize,
    /// Set by a compaction and cleared by the next answer: until a call has measured the new history, the
    /// estimate alone does not start another one.
    pub compacted: bool,
    /// About how many tokens the context held right after the last compaction, 0 when there was none since the
    /// history was opened or replaced; see [`compaction::compaction_due`].
    pub compacted_to: u64,
    /// Automatic compactions that failed in a row; each makes the next wait for more growth.
    pub compaction_failures: u32,
    /// Instruction files below the working directory already given to the model with a file read.
    pub nested_instructions: HashSet<PathBuf>,
    /// What the last rewind took away, until the next message: [`Session::redo`] puts it back.
    pub redo: Option<Redo>,
    /// What the session's model calls have cost, in US dollars, its subagents' included; only calls whose
    /// model's price is known count.
    pub spent: f64,
    /// For a subagent, what the person asked in the session that started it, which auto mode's reviewer weighs
    /// its calls against: the subagent's own messages come from the agent, not the person. `None` elsewhere.
    pub person_asked: Option<Vec<String>>,
    /// The goal the model is sent back to at the end of its answers (`/goal`).
    pub goal: Option<codezal_store::Goal>,
}

impl State {
    /// A session's state as it opens: its history, title and mode, with nothing allowed or measured yet.
    pub(crate) fn new(items: Vec<Item>, title: Option<String>, mode: String) -> State {
        State {
            items,
            title,
            model: None,
            mode,
            always_allow: HashSet::new(),
            allowed_commands: Vec::new(),
            allowed_folders: Vec::new(),
            allowed_sites: Vec::new(),
            context_tokens: 0,
            context_len: 0,
            compacted: false,
            compacted_to: 0,
            compaction_failures: 0,
            spent: 0.0,
            nested_instructions: HashSet::new(),
            redo: None,
            thinking: None,
            person_asked: None,
            goal: None,
        }
    }
}

/// The `/goal` command a message is, if it is one: a single text part starting with `/goal`.
fn goal_command(parts: &[Part]) -> Option<Result<goal::Command, String>> {
    match parts {
        [Part::Text { text }] => goal::command(text),
        _ => None,
    }
}

/// Frees a session's turn when the turn ends, however it ends. Without it a turn that panicked would leave the
/// session refusing every later prompt as "already running".
struct EndTurn<'a>(&'a Session);

impl Drop for EndTurn<'_> {
    fn drop(&mut self) {
        self.0.end_turn();
    }
}

pub struct Session {
    pub id: String,
    pub cwd: PathBuf,
    pub state: Mutex<State>,
    pub(crate) registry: StdMutex<Registry>,
    turn: StdMutex<Option<TurnCtl>>,
    /// MCP connections, closed with the session.
    pub mcp: Mutex<Vec<Arc<codezal_tools::mcp::Connection>>>,
    /// The prompts its MCP servers offer, each a `/mcp:<server>:<prompt>` command.
    pub mcp_prompts: StdMutex<Vec<McpPrompt>>,
    /// How each MCP server the session asked for came up, in the order they were named.
    pub mcp_servers: StdMutex<Vec<McpServerState>>,
    /// The session that started this one as a subagent.
    pub parent: Option<String>,
    /// The agent a subagent session runs as; its prompt is added to the system prompt.
    pub(crate) agent: Option<crate::agents::Agent>,
    /// Instructions the client gave in `_meta.codezal.instructions` when it opened the session, added to the
    /// system prompt. Not stored: a client that wants them sends them each time it opens the session, so changed
    /// instructions apply from then on. Subagents do not get them; they answer this session, not the client.
    pub(crate) instructions: Option<String>,
    /// MCP tools always declared, as the client named them in `_meta.codezal.directTools` (patterns, `*` for any
    /// text); the others may be held back and run through a search ([`on_demand`]).
    pub(crate) direct_tools: Vec<String>,
    /// Held-back MCP tools the history calls by their own names, in the order called; they stay declared for the
    /// rest of the session.
    pub(crate) called_tools: StdMutex<Vec<String>>,
    /// The current turn's last model call, kept to keep its cache alive after the turn ([`keep_warm`]).
    pub(crate) last_call: StdMutex<Option<keep_warm::LastCall>>,
    /// Stops keeping the cache alive, while it is.
    pub(crate) warm: StdMutex<Option<CancellationToken>>,
    /// Minutes the coming turn asked its cache kept after it; `None` leaves it to the config.
    pub(crate) warm_for: StdMutex<Option<u64>>,
    /// The coming turn asked its prompt cached for an hour rather than five minutes ([`keep_warm`]).
    pub(crate) hour_cache: std::sync::atomic::AtomicBool,
    /// Subagent sessions this one started, by id, so the model can continue them.
    pub(crate) children: Mutex<HashMap<String, Arc<Session>>>,
    /// What subagents used during the current tool run, added to the turn's usage when it ends.
    pub(crate) child_usage: StdMutex<Vec<Usage>>,
    /// What stops each `subagent` call of the current tool run on its own, by call id, those waiting to start
    /// included: the user may stop one subagent and let the turn and the others go on.
    subagent_stops: StdMutex<HashMap<String, CancellationToken>>,
    /// Held while one of this session's subagents asks a permission question: subagents running together would
    /// otherwise ask at once, and a client shows one question at a time.
    pub(crate) permission_lock: Arc<Mutex<()>>,
    /// The store of file snapshots for the repository worked in, found on first use.
    snapshots: OnceLock<Option<Snapshots>>,
    /// Set when a snapshot failed or took too long: later messages go on without one rather than wait again.
    snapshots_off: AtomicBool,
    /// Commands running in the background. A subagent shares its parent's, so they outlive it and the parent can
    /// read and stop them; they stop when the session is closed.
    pub(crate) jobs: Arc<codezal_exec::Jobs>,
    /// The alarm the model set and what wakes the session when it is idle; see [`wake`].
    pub(crate) wake: wake::Wake,
    /// Subagents running in the background, and the answers of those that finished.
    pub(crate) background: crate::subagent::Background,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.wake.close();
    }
}

pub const REJECTED_RESULT: &str = "The user declined to run this tool call.";
/// The start of a call's result when a `beforeTool` hook refused it; what the hook said follows.
pub const REFUSED_BY_HOOK: &str = "A hook refused this call:";
/// How often `afterTurn` hooks may send the model back to work in one turn, so two that disagree cannot keep it
/// going for ever.
const HOOK_CONTINUES: u32 = 3;
/// How the message that sends the model back to work for an `afterTurn` hook starts.
const HOOK_NOTE: &str = "[A hook did not let the turn end yet. It said:]";
/// What a call refused by a kept rule gets, followed by the rule.
pub const REFUSED_BY_RULE: &str =
    "The user's permission rules refuse this call; do not try to get around them. The rule:";
pub const CANCELLED_RESULT: &str = "The tool call was cancelled by the user before it ran.";
pub const SUPERSEDED_TEXT: &str = "superseded by a new user message";

/// Said to a subagent before its last model call.
const LAST_STEP: &str = "You have reached the last of the model calls you get for this task. Tools are off: do not \
call any, since a call now is not run and ends your work without an answer. Answer in text only, with what you \
found or did so far and what is left undone, so the agent that gave you the task can carry on from it.";
/// The result of a tool a subagent called on its last model call, which does not run.
const STEP_LIMIT_RESULT: &str = "not run: the subagent had used all its model calls";

enum StreamEnd {
    Done(Option<FinishReason>),
    Cancelled,
    Cut(Steer),
}

#[derive(Debug, Clone)]
pub struct ToolCallItem {
    pub call_id: String,
    pub name: String,
    pub arguments: String,
}

impl Session {
    pub fn new(
        id: String,
        cwd: PathBuf,
        items: Vec<Item>,
        title: Option<String>,
        mode: String,
    ) -> Session {
        Session {
            id,
            cwd,
            state: Mutex::new(State::new(items, title, mode)),
            registry: StdMutex::new(base_tools()),
            turn: StdMutex::new(None),
            mcp: Mutex::new(Vec::new()),
            mcp_prompts: StdMutex::new(Vec::new()),
            mcp_servers: StdMutex::new(Vec::new()),
            parent: None,
            agent: None,
            instructions: None,
            direct_tools: Vec::new(),
            called_tools: StdMutex::new(Vec::new()),
            last_call: StdMutex::new(None),
            warm: StdMutex::new(None),
            warm_for: StdMutex::new(None),
            hour_cache: std::sync::atomic::AtomicBool::new(false),
            children: Mutex::new(HashMap::new()),
            child_usage: StdMutex::new(Vec::new()),
            subagent_stops: StdMutex::new(HashMap::new()),
            permission_lock: Arc::new(Mutex::new(())),
            snapshots: OnceLock::new(),
            snapshots_off: AtomicBool::new(false),
            jobs: Default::default(),
            wake: Default::default(),
            background: Default::default(),
        }
    }

    /// The system prompt for this session's next model call; `wakes` when the client starts a turn for news,
    /// `pictures` when it shows pictures in replies.
    pub(crate) fn system_prompt(
        &self,
        eng: &Engine,
        planning: bool,
        wakes: bool,
        pictures: bool,
    ) -> String {
        let mut base = crate::prompt::system_prompt(&self.cwd, eng.home());
        if eng.config.memory {
            base.push_str(&crate::memory::prompt_section(eng.home(), &self.cwd));
        }
        let mut p = match &self.agent {
            Some(a) => a.system_prompt(&base),
            None => base,
        };
        // A subagent's turn is its parent's call, which no news wakes again.
        if wakes && self.parent.is_none() {
            p.push_str("\n\n");
            p.push_str(crate::prompt::WAITING);
        }
        // A subagent's answer goes to the model that called it, not to the person.
        if pictures && self.parent.is_none() {
            p.push_str("\n\n");
            p.push_str(crate::prompt::PICTURES);
        }
        if planning {
            p.push_str("\n\n");
            p.push_str(if self.parent.is_some() {
                crate::prompt::PLAN_MODE_SUBAGENT
            } else {
                crate::prompt::PLAN_MODE
            });
        }
        if let Some(n) = self.subagent_steps(eng) {
            p.push_str(&format!(
                "\n\nYou have at most {n} model calls for this task, the last of them for your answer: look \
                 where the answer is likely to be, not everywhere."
            ));
        }
        if let Some(text) = &self.instructions {
            crate::prompt::add_client_instructions(&mut p, text);
        }
        p
    }

    /// Model calls one turn of this session may make. A subagent gets fewer: the turn that called it waits for
    /// it.
    pub(crate) fn step_limit(&self, eng: &Engine) -> u32 {
        self.subagent_steps(eng)
            .unwrap_or(eng.config.max_iterations)
    }

    /// The model calls a subagent was given, by its definition or the config; none is given unless asked for,
    /// since a subagent stopped midway leaves its task to be done again. At most a turn's own limit.
    fn subagent_steps(&self, eng: &Engine) -> Option<u32> {
        self.parent.as_ref()?;
        let all = eng.config.max_iterations.max(1);
        self.agent
            .as_ref()
            .and_then(|a| a.steps)
            .or(eng.config.subagent_max_iterations)
            .map(|n| n.clamp(1, all))
    }

    pub fn registry(&self) -> Registry {
        self.registry.lock().map(|r| r.clone()).unwrap_or_default()
    }

    pub fn add_tool(&self, tool: Arc<dyn Tool>) {
        if let Ok(mut r) = self.registry.lock() {
            r.add(tool);
        }
    }

    fn end_turn(&self) {
        if let Ok(mut t) = self.turn.lock() {
            *t = None;
        }
        // News that came after the turn's last model call is for a turn of its own.
        self.wake.poke();
    }

    pub fn is_running(&self) -> bool {
        self.turn.lock().map(|t| t.is_some()).unwrap_or(false)
    }

    /// Makes the running turn one that may not change files; see [`TurnCtl::read_only`].
    pub(crate) fn set_read_only_turn(&self) {
        if let Ok(mut t) = self.turn.lock() {
            if let Some(t) = t.as_mut() {
                t.read_only = true;
            }
        }
    }

    /// Whether the running turn may not change files.
    pub(crate) fn read_only_turn(&self) -> bool {
        self.turn
            .lock()
            .map(|t| t.as_ref().is_some_and(|t| t.read_only))
            .unwrap_or(false)
    }

    /// Stops the running turn; with none running, the subagents working in the background, which are then all
    /// that runs.
    pub fn cancel(&self) {
        if let Ok(t) = self.turn.lock() {
            if let Some(t) = t.as_ref() {
                t.cancel.cancel();
                self.wake.hush();
            } else {
                self.background.stop_all();
            }
        }
    }

    /// Queues a steering message for the running turn and waits until it is in the history.
    pub async fn steer(&self, eng: &Engine, blocks: Vec<ContentBlock>) -> Result<(), RpcError> {
        let model = self.state.lock().await.model.clone();
        let takes = crate::pictures::Takes::of(eng, model.as_deref());
        let mut parts = crate::pictures::prompt_parts(&blocks, takes)?;
        if parts.is_empty() {
            return Err(RpcError::invalid_params("the steering prompt is empty"));
        }
        // A message sent while the model works is a prompt too, and the same hooks have their say. They run under
        // the turn's cancel token, so stopping the turn stops them too rather than leaving them to their timeout.
        let cancel = {
            let guard = self
                .turn
                .lock()
                .map_err(|_| RpcError::internal("turn lock poisoned"))?;
            match guard.as_ref() {
                Some(t) => t.cancel.clone(),
                None => {
                    return Err(RpcError::invalid_request(
                        "no turn is running; send session/prompt instead",
                    ))
                }
            }
        };
        self.before_prompt(eng, &mut parts, &cancel).await?;
        if cancel.is_cancelled() {
            return Err(RpcError::invalid_request(
                "the turn was stopped before the message could be added",
            ));
        }
        let (ack, done) = oneshot::channel();
        {
            let guard = self
                .turn
                .lock()
                .map_err(|_| RpcError::internal("turn lock poisoned"))?;
            let Some(t) = guard.as_ref() else {
                return Err(RpcError::invalid_request(
                    "no turn is running; send session/prompt instead",
                ));
            };
            t.steer
                .send(Steer { parts, ack })
                .map_err(|_| RpcError::invalid_request("the turn has ended"))?;
        }
        done.await.map_err(|_| {
            RpcError::invalid_request("the turn ended before the message could be added")
        })
    }

    fn notify(&self, client: &Arc<dyn Client>, update: SessionUpdate) {
        client.notify(SessionNotification {
            session_id: self.id.clone(),
            update,
        });
    }

    /// Adds a model call to the usage ledger, and what it cost to the session's total and the session file when
    /// the model's price is known.
    pub(crate) async fn charge(
        &self,
        eng: &Engine,
        provider: Option<&str>,
        model: &str,
        t: Tokens,
    ) {
        let cost = eng.prices.cost(provider, model, t);
        crate::usage::record(
            eng.home(),
            &crate::usage::Call::new(&self.id, provider, model, t, cost),
        );
        if let Some(cost) = cost {
            self.add_spent(eng, cost).await;
        }
    }

    /// Adds `usd` to the session's total and writes the new total to the session file.
    pub(crate) async fn add_spent(&self, eng: &Engine, usd: f64) {
        if usd <= 0.0 {
            return;
        }
        let total = {
            let mut st = self.state.lock().await;
            st.spent += usd;
            st.spent
        };
        if let Err(e) = eng.store.append(&self.id, &[Record::Spent { usd: total }]) {
            tracing::error!("session {}: cannot write its cost: {e:#}", self.id);
        }
    }

    /// The session's cost so far as ACP reports it; none until a call of a priced model was made.
    pub async fn cost(&self) -> Option<Cost> {
        let spent = self.state.lock().await.spent;
        (spent > 0.0).then(|| Cost {
            amount: spent,
            currency: "USD".into(),
        })
    }

    /// How full the context is and what the session has cost, for a client that opened the session again: the
    /// context is estimated, as no call has measured it yet.
    pub async fn usage(&self, eng: &Engine) -> SessionUpdate {
        let model = self.state.lock().await.model.clone();
        let window = eng.context_window(model.as_deref());
        let overhead = eng
            .resolve(model.as_deref())
            .map(|(p, _)| self.overhead(eng, p.as_ref(), window))
            .unwrap_or(0);
        let used = context_estimate(&*self.state.lock().await, overhead);
        SessionUpdate::UsageUpdate {
            used,
            size: window,
            cost: self.cost().await,
            meta: None,
        }
    }

    /// Appends items to the history and the session file.
    async fn push(&self, eng: &Engine, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        if let Err(e) = eng.store.append_items(&self.id, &items) {
            tracing::error!("session {}: cannot write history: {e:#}", self.id);
        }
        self.state.lock().await.items.extend(items);
    }

    /// Runs one prompt turn.
    /// Marks a turn as running, so that a cancel or steering message that arrives before the turn's task has
    /// started still reaches it. The server calls this in its read loop, in message order.
    pub fn begin_turn(&self) -> Result<TurnStart, RpcError> {
        self.begin_turn_with(CancellationToken::new())
    }

    /// Like [`Session::begin_turn`], with a cancel token given: a subagent's turn stops with its parent's.
    pub(crate) fn begin_turn_with(&self, cancel: CancellationToken) -> Result<TurnStart, RpcError> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut t = self
            .turn
            .lock()
            .map_err(|_| RpcError::internal("turn lock poisoned"))?;
        if t.is_some() {
            return Err(RpcError::invalid_request(
                "a turn is already running in this session",
            ));
        }
        self.stop_keeping_warm();
        *t = Some(TurnCtl {
            cancel: cancel.clone(),
            steer: tx,
            read_only: false,
        });
        self.wake.turn_began();
        Ok(TurnStart { cancel, rx })
    }

    /// Runs one prompt turn.
    pub async fn prompt(
        self: &Arc<Self>,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        blocks: Vec<ContentBlock>,
    ) -> Result<PromptResponse, RpcError> {
        let start = self.begin_turn()?;
        self.run_prompt(eng, client, start, blocks).await
    }

    /// Runs a turn reserved with [`Session::begin_turn`].
    pub async fn run_prompt(
        self: &Arc<Self>,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        start: TurnStart,
        blocks: Vec<ContentBlock>,
    ) -> Result<PromptResponse, RpcError> {
        let TurnStart { cancel, mut rx } = start;
        let turn = EndTurn(self);
        self.wake.person_wrote();
        let model = self.state.lock().await.model.clone();
        let takes = crate::pictures::Takes::of(eng, model.as_deref());
        let result = match crate::pictures::prompt_parts(&blocks, takes) {
            Err(e) => Err(e),
            Ok(parts) if self.compact_command(&parts).is_some() => {
                let focus = self.compact_command(&parts).flatten();
                self.compact_on_request(eng, client, &cancel, focus.as_deref())
                    .await
            }
            Ok(parts) if self.parent.is_none() && goal_command(&parts).is_some() => {
                self.run_goal_command(eng, client, parts, &cancel, &mut rx)
                    .await
            }
            Ok(mut parts) => {
                let ready = async {
                    self.expand_mcp_prompt(&mut parts, &cancel).await?;
                    self.expand_skill_command(eng, &mut parts)?;
                    if parts.is_empty() {
                        return Err(RpcError::invalid_params("the prompt is empty"));
                    }
                    self.expand_command(&mut parts).await?;
                    self.before_prompt(eng, &mut parts, &cancel).await
                }
                .await;
                match ready {
                    Err(e) => Err(e),
                    Ok(()) => self.run_turn(eng, client, parts, &cancel, &mut rx).await,
                }
            }
        };
        if matches!(&result, Ok(r) if r.stop_reason == StopReason::Cancelled) {
            self.goal_stopped(eng, client).await;
        }
        // Before the turn ends, so the next turn, which stops it, cannot start first.
        self.keep_warm_after_turn(eng);
        drop(turn);
        // Steering that arrived after the last check gets an error through its dropped ack.
        rx.close();
        while rx.try_recv().is_ok() {}
        result
    }

    /// Runs `/goal`: pausing or stopping needs no model call; setting or resuming runs a turn toward the goal.
    async fn run_goal_command(
        self: &Arc<Self>,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        parts: Vec<Part>,
        cancel: &CancellationToken,
        steer_rx: &mut mpsc::UnboundedReceiver<Steer>,
    ) -> Result<PromptResponse, RpcError> {
        let cmd = goal_command(&parts)
            .unwrap_or_else(|| Err("not a /goal message".into()))
            .map_err(RpcError::invalid_params)?;
        // Checked before the goal changes, as a turn would be: no provider means no goal to work toward.
        let model_override = self.state.lock().await.model.clone();
        eng.resolve(model_override.as_deref())?;
        match self.goal_command(eng, client, cmd).await? {
            Some(text) => {
                self.run_turn(eng, client, vec![Part::Text { text }], cancel, steer_rx)
                    .await
            }
            None => Ok(PromptResponse {
                stop_reason: StopReason::EndTurn,
                usage: None,
                meta: None,
            }),
        }
    }

    /// Replaces an `/init` or `/review` message with the instructions it stands for; `/review` also makes the
    /// turn one that may not change files. A subagent's task comes from a model and is taken as it is written.
    async fn expand_command(&self, parts: &mut [Part]) -> Result<(), RpcError> {
        if self.parent.is_some() {
            return Ok(());
        }
        let Some(Part::Text { text }) = parts.first_mut() else {
            return Ok(());
        };
        if let Some(focus) = crate::commands::argument(text, "init") {
            let place = crate::prompt::git_root(&self.cwd).unwrap_or_else(|| self.cwd.clone());
            *text = crate::commands::init_prompt(&place, focus);
        } else if let Some(arg) = crate::commands::argument(text, "review") {
            let review = crate::commands::resolve_review(&self.cwd, arg).await;
            if review.target == crate::commands::Target::NoRepository && review.focus.is_empty() {
                return Err(RpcError::invalid_params(
                    "this folder is not in a git repository, so there are no changes to review; say what to \
                     look at: /review <files or question>",
                ));
            }
            *text = crate::commands::review_prompt(&review);
            self.set_read_only_turn();
        }
        Ok(())
    }

    /// Replaces a `/skill:<name>` message with the skill's text; see [`crate::prompt::expand_skill_command`].
    fn expand_skill_command(&self, eng: &Engine, parts: &mut [Part]) -> Result<(), RpcError> {
        let Some(Part::Text { text }) = parts.first_mut() else {
            return Ok(());
        };
        if !text.trim_start().starts_with("/skill:") {
            return Ok(());
        }
        let skills = crate::prompt::skills(&self.cwd, eng.home());
        match crate::prompt::expand_skill_command(text, &skills) {
            Some(Ok(expanded)) => *text = expanded,
            Some(Err(_))
                if crate::prompt::expand_skill_command(
                    text,
                    &crate::prompt::all_skills(&self.cwd, eng.home()),
                )
                .is_some_and(|r| r.is_ok()) =>
            {
                return Err(RpcError::invalid_params(
                    "that skill is turned off; turn it on in the settings to run it",
                ));
            }
            Some(Err(e)) => return Err(RpcError::invalid_params(e)),
            None => {}
        }
        Ok(())
    }

    /// Gives the session a title of the user's choosing, in place of the one taken from its first message.
    pub async fn rename(
        &self,
        eng: &Engine,
        client: &Arc<dyn Client>,
        title: &str,
    ) -> Result<(), RpcError> {
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            return Err(RpcError::invalid_params("a title needs some text"));
        }
        eng.store
            .append(
                &self.id,
                &[Record::Title {
                    title: title.clone(),
                }],
            )
            .map_err(|e| RpcError::internal(format!("{e:#}")))?;
        self.state.lock().await.title = Some(title.clone());
        self.notify(
            client,
            SessionUpdate::SessionInfoUpdate {
                title: Some(title),
                updated_at: Some(chrono::Utc::now().to_rfc3339()),
                meta: None,
            },
        );
        Ok(())
    }

    /// Titles a session that has none by its first message; the title, when it gave one.
    async fn set_title_from(
        &self,
        eng: &Engine,
        client: &Arc<dyn Client>,
        parts: &[Part],
    ) -> Option<String> {
        let mut st = self.state.lock().await;
        if st.title.is_some() {
            return None;
        }
        let title = title_from(parts)?;
        st.title = Some(title.clone());
        drop(st);
        if let Err(e) = eng.store.append(
            &self.id,
            &[Record::Title {
                title: title.clone(),
            }],
        ) {
            tracing::error!("session {}: cannot write title: {e:#}", self.id);
        }
        self.notify(
            client,
            SessionUpdate::SessionInfoUpdate {
                title: Some(title.clone()),
                updated_at: Some(chrono::Utc::now().to_rfc3339()),
                meta: None,
            },
        );
        Some(title)
    }

    async fn run_turn(
        self: &Arc<Self>,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        parts: Vec<Part>,
        cancel: &CancellationToken,
        steer_rx: &mut mpsc::UnboundedReceiver<Steer>,
    ) -> Result<PromptResponse, RpcError> {
        // Fail before storing anything when no provider or model is set, so retries do not pile up messages.
        let model_override = self.state.lock().await.model.clone();
        eng.resolve(model_override.as_deref())?;
        let derived = self.set_title_from(eng, client, &parts).await;
        self.state.lock().await.redo = None;
        let checkpoint = self.checkpoint(eng).await;
        self.push(
            eng,
            vec![Item::User {
                content: parts,
                checkpoint: checkpoint.clone(),
            }],
        )
        .await;
        let result = self.turn_loop(eng, client, cancel, steer_rx).await;
        if let Some(start) = &checkpoint {
            self.turn_ended(eng, start).await;
        }
        // A better title than the message's first line, once the model has answered it; not for a subagent's
        // session, which its task names, a skill run, which its command names, a turn that was stopped, or an
        // unattended run (`codezal exec`), whose process often ends with the turn and would cut the call off after
        // paying for it.
        if let (Some(derived), Ok(r)) = (derived, &result) {
            if eng.auto_title()
                && self.parent.is_none()
                && !derived.starts_with("/skill:")
                && matches!(r.stop_reason, StopReason::EndTurn)
                && client.asking() != crate::Asking::Nobody
            {
                tokio::spawn(
                    self.clone()
                        .title_by_model(eng.clone(), client.clone(), derived),
                );
            }
        }
        result
    }

    /// The model's answers and tool calls for the message just added, until the turn ends.
    async fn turn_loop(
        self: &Arc<Self>,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        cancel: &CancellationToken,
        steer_rx: &mut mpsc::UnboundedReceiver<Steer>,
    ) -> Result<PromptResponse, RpcError> {
        let mut usage = Usage {
            input_tokens: 0,
            output_tokens: 0,
            total_tokens: 0,
            cached_read_tokens: None,
            cached_write_tokens: None,
        };
        let done = |reason: StopReason, usage: &Usage| PromptResponse {
            stop_reason: reason,
            usage: Some(usage.clone()),
            meta: None,
        };
        let mut calls_made = 0u32;
        let limit = self.step_limit(eng);
        // A subagent is told on its last call to answer now, once.
        let mut told_to_answer = false;
        // Set once a too-long request was answered by compacting, so a second refusal ends the turn instead of
        // compacting again and again; cleared by the next answer.
        let mut compacted_for_overflow = false;
        // Likewise for reasoning blocks the provider refused, which are dropped from the history once.
        let mut stripped_reasoning = false;
        // Times an `afterTurn` hook sent the model back to work.
        let mut hook_continues = 0u32;
        let mut checked = guard::Sent::default();
        loop {
            if cancel.is_cancelled() {
                return Ok(done(StopReason::Cancelled, &usage));
            }
            calls_made += 1;
            if calls_made > limit {
                return Ok(done(StopReason::MaxTurnRequests, &usage));
            }
            // A subagent's last call goes to its answer, so stopping it at its limit still gives the turn that
            // waits for it what it found rather than nothing.
            let last_step = self.parent.is_some() && calls_made == limit;
            if last_step && !told_to_answer {
                told_to_answer = true;
                self.push(eng, vec![Item::user_text(LAST_STEP)]).await;
            }
            // Background commands that ended since the model last heard, and the alarm if it went off: it may be
            // waiting on one. A subagent's commands too, as they are shared; the session the person talks to is
            // told, not a subagent at work.
            if self.parent.is_none() {
                if let Some(news) = self.take_news() {
                    self.push(eng, vec![Item::user_text(news)]).await;
                }
            }
            let model_override = self.state.lock().await.model.clone();
            let (provider, model) = eng.resolve(model_override.as_deref())?;
            let provider_id = eng.provider_id(model_override.as_deref());
            self.compact(eng, client, &provider, &model, cancel, Why::Full)
                .await;

            let registry = self.registry();
            // Read on its own: the history below is read under the same lock, held to the end of the statement.
            let effort = self
                .state
                .lock()
                .await
                .thinking
                .clone()
                .or_else(|| eng.config.thinking.clone());
            let planning = self.state.lock().await.mode == MODE_PLAN;
            let mut items = self.state.lock().await.items.clone();
            // A tool called in the history is declared, though its call may come from before it was held back.
            self.note_called(&items);
            let tools = self.declared_tools(
                eng,
                offered(
                    &registry,
                    provider.as_ref(),
                    eng.config.web_search,
                    eng.search_engine().as_ref(),
                    eng.advisor_model().is_some(),
                ),
                eng.context_window(model_override.as_deref()),
            );
            codezal_providers::documents::fit_documents(
                &mut items,
                crate::pictures::pdf_input(eng, provider_id.as_deref(), &model, provider.as_ref()),
            );
            codezal_providers::images::fit_images(
                &mut items,
                crate::pictures::max_images(provider_id.as_deref(), &model),
            );
            let req = ModelRequest {
                model: model.clone(),
                system: self.system_prompt(eng, planning, client.wakes(), client.shows_pictures()),
                items,
                tools,
                max_tokens: eng.config.max_output_tokens,
                cache_key: Some(self.id.clone()),
                effort,
                cache_hour: self.cache_hour(),
            };
            self.note_call(&provider, provider_id.as_deref(), &req);
            let stream = tokio::select! {
                r = provider.stream(&req) => r,
                _ = cancel.cancelled() => return Ok(done(StopReason::Cancelled, &usage)),
            };
            let mut stream = match stream {
                Ok(s) => s,
                Err(e) if e.is_context_overflow() && !compacted_for_overflow => {
                    compacted_for_overflow = true;
                    if self
                        .compact(eng, client, &provider, &model, cancel, Why::TooLong)
                        .await
                        .done()
                    {
                        continue;
                    }
                    return Err(provider_error(e));
                }
                Err(e) if e.is_reasoning_rejected() && !stripped_reasoning => {
                    stripped_reasoning = true;
                    if self.strip_reasoning(eng).await {
                        continue;
                    }
                    return Err(provider_error(e));
                }
                Err(e) => return Err(provider_error(e)),
            };

            // All the answer's text, kept if the response is cut short.
            let mut text = String::new();
            // The response as it goes into the history: reasoning, text and tool calls in the order the model
            // produced them, which Anthropic checks reasoning blocks against. `segment` is text not placed yet.
            let mut body: Vec<Item> = Vec::new();
            let mut segment = String::new();
            // What the person was last sent in this call: an answer's text or a note between tool calls, which a blank
            // line keeps apart when one follows the other.
            let mut said: Option<Said> = None;
            let flush = |body: &mut Vec<Item>, segment: &mut String| {
                if !segment.is_empty() {
                    body.push(Item::Assistant {
                        text: std::mem::take(segment),
                    });
                }
            };
            let mut calls: Vec<ToolCallItem> = Vec::new();
            let mut stream_error = None;
            // Whether this call reported its usage; `usage` is the whole turn's and says nothing about it.
            let mut measured = false;
            let end = loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break StreamEnd::Cancelled,
                    Some(s) = steer_rx.recv() => break StreamEnd::Cut(s),
                    ev = stream.next() => match ev {
                        None => break StreamEnd::Done(None),
                        Some(Ok(ModelEvent::TextDelta(t))) => {
                            text.push_str(&t);
                            segment.push_str(&t);
                            let shown = if said == Some(Said::Update) { format!("\n\n{t}") } else { t };
                            said = Some(Said::Text);
                            self.notify(client, SessionUpdate::AgentMessageChunk { content: ContentBlock::text(shown), message_id: None, meta: None, });
                        }
                        // Kept in the history as the thinking block it came in, so neither `text` nor `segment`.
                        Some(Ok(ModelEvent::Update(t))) if t.trim() != INTERRUPTED_UPDATE => {
                            let shown = if said == Some(Said::Text) { format!("\n\n{t}") } else { t };
                            said = Some(Said::Update);
                            self.notify(client, SessionUpdate::AgentMessageChunk { content: ContentBlock::text(shown), message_id: None, meta: None, });
                        }
                        Some(Ok(ModelEvent::Update(_))) => {}
                        Some(Ok(ModelEvent::ReasoningDelta(t))) => {
                            self.notify(client, SessionUpdate::AgentThoughtChunk { content: ContentBlock::text(t), message_id: None, meta: None, });
                        }
                        Some(Ok(ModelEvent::Reasoning { text, signature, redacted })) => {
                            flush(&mut body, &mut segment);
                            body.push(Item::Reasoning { text, signature, redacted });
                        }
                        Some(Ok(ModelEvent::ToolCall { call_id, name, arguments })) => {
                            flush(&mut body, &mut segment);
                            body.push(Item::ToolCall { call_id: call_id.clone(), name: name.clone(), arguments: arguments.clone() });
                            // The history keeps the call as the model made it; a held tool's call runs as the tool's own.
                            let (name, arguments) = on_demand::unwrap_call(&registry, &self.direct_tools, &name, &arguments);
                            self.announce_call(client, &registry, &call_id, &name, &arguments);
                            calls.push(ToolCallItem { call_id, name, arguments });
                        }
                        Some(Ok(ModelEvent::Usage { input_tokens, output_tokens, cache_read_tokens, cache_write_tokens })) => {
                            usage.input_tokens += input_tokens;
                            usage.output_tokens += output_tokens;
                            // Reported only once a provider has said anything about its cache.
                            if cache_read_tokens > 0 || usage.cached_read_tokens.is_some() {
                                *usage.cached_read_tokens.get_or_insert(0) += cache_read_tokens;
                            }
                            if cache_write_tokens > 0 || usage.cached_write_tokens.is_some() {
                                *usage.cached_write_tokens.get_or_insert(0) += cache_write_tokens;
                            }
                            usage.total_tokens = usage.input_tokens + usage.output_tokens;
                            measured = true;
                            {
                                let mut st = self.state.lock().await;
                                st.context_tokens = input_tokens + output_tokens;
                                st.context_len = st.items.len();
                                st.compacted = false;
                            }
                            let tokens = Tokens { input: input_tokens, output: output_tokens, cache_read: cache_read_tokens, cache_write: cache_write_tokens, hour: req.cache_hour };
                            self.charge(eng, provider_id.as_deref(), &model, tokens).await;
                            self.notify(client, SessionUpdate::UsageUpdate { used: input_tokens + output_tokens, size: eng.context_window(model_override.as_deref()), cost: self.cost().await, meta: None });
                        }
                        Some(Ok(ModelEvent::Finished(r))) => break StreamEnd::Done(Some(r)),
                        Some(Err(e)) => { stream_error = Some(e); break StreamEnd::Done(None); }
                    }
                }
            };
            drop(stream);

            let partial = (!text.is_empty()).then(|| Item::Assistant { text: text.clone() });
            match end {
                StreamEnd::Cancelled => {
                    self.push(eng, partial.into_iter().collect()).await;
                    self.drop_calls(client, &calls, CANCELLED_RESULT);
                    return Ok(done(StopReason::Cancelled, &usage));
                }
                StreamEnd::Cut(s) => {
                    self.push(eng, partial.into_iter().collect()).await;
                    self.drop_calls(client, &calls, SUPERSEDED_TEXT);
                    self.inject(eng, s).await;
                    continue;
                }
                StreamEnd::Done(finish) => {
                    if let Some(e) = stream_error {
                        // Some providers refuse an oversized request only once the stream has started.
                        if e.is_context_overflow()
                            && !compacted_for_overflow
                            && partial.is_none()
                            && calls.is_empty()
                        {
                            compacted_for_overflow = true;
                            if self
                                .compact(eng, client, &provider, &model, cancel, Why::TooLong)
                                .await
                                .done()
                            {
                                continue;
                            }
                        }
                        self.push(eng, partial.into_iter().collect()).await;
                        self.drop_calls(client, &calls, "the model response failed");
                        return Err(provider_error(e));
                    }
                    compacted_for_overflow = false;
                    stripped_reasoning = false;
                    flush(&mut body, &mut segment);
                    self.push(eng, body).await;
                    {
                        let mut st = self.state.lock().await;
                        // The answer is counted in the call's output tokens; only what comes after it is
                        // estimated.
                        if measured {
                            st.context_len = st.items.len();
                        }
                        // Cleared here as well as at a usage report, for providers that send none.
                        st.compacted = false;
                    }
                    if last_step && !calls.is_empty() {
                        // Told to answer, it called tools anyway: they do not run, and it stops here.
                        self.drop_calls(client, &calls, STEP_LIMIT_RESULT);
                        let results = calls
                            .iter()
                            .map(|c| Item::ToolResult {
                                call_id: c.call_id.clone(),
                                output: STEP_LIMIT_RESULT.into(),
                                is_error: true,
                                images: vec![],
                            })
                            .collect();
                        self.push(eng, results).await;
                        return Ok(done(StopReason::MaxTurnRequests, &usage));
                    }
                    if calls.is_empty() {
                        if let Ok(s) = steer_rx.try_recv() {
                            self.inject(eng, s).await;
                            continue;
                        }
                        let reason = match finish {
                            Some(FinishReason::Length) => StopReason::MaxTokens,
                            Some(FinishReason::Refusal) => StopReason::Refusal,
                            _ => StopReason::EndTurn,
                        };
                        if reason == StopReason::EndTurn
                            && self.parent.is_none()
                            && hook_continues < HOOK_CONTINUES
                        {
                            if let Some(why) = self.after_turn(eng, &text, cancel).await {
                                hook_continues += 1;
                                self.push(
                                    eng,
                                    vec![Item::user_text(format!("{HOOK_NOTE}\n{why}"))],
                                )
                                .await;
                                continue;
                            }
                        }
                        // An empty answer, or a task list left open, is sent back once.
                        if reason == StopReason::EndTurn {
                            let note = {
                                let st = self.state.lock().await;
                                guard::next(&st.items, &text, &mut checked)
                            };
                            if let Some(note) = note {
                                self.notify(
                                    client,
                                    SessionUpdate::UserMessageChunk {
                                        content: ContentBlock::text(note.clone()),
                                        message_id: None,
                                        meta: Some(wake::news_meta()),
                                    },
                                );
                                self.push(eng, vec![Item::user_text(note)]).await;
                                continue;
                            }
                        }
                        if reason == StopReason::EndTurn && self.parent.is_none() {
                            if let Some(next) = self.goal_next(eng, client, &text).await {
                                // Told as it is stored, so a client shows the runs apart as a reopened chat does.
                                self.notify(
                                    client,
                                    SessionUpdate::UserMessageChunk {
                                        content: ContentBlock::text(next.clone()),
                                        message_id: None,
                                        meta: Some(wake::news_meta()),
                                    },
                                );
                                self.push(eng, vec![Item::user_text(next)]).await;
                                // Each run toward the goal has the steps of a turn of its own.
                                calls_made = 0;
                                continue;
                            }
                        }
                        return Ok(done(reason, &usage));
                    }
                }
            }

            self.keep_warm_while_tools(eng);
            let results = self.run_tools(eng, client, &registry, &calls, cancel).await;
            self.stop_keeping_warm();
            self.push(eng, results).await;
            let children: Vec<Usage> = self
                .child_usage
                .lock()
                .map(|mut u| u.drain(..).collect())
                .unwrap_or_default();
            for u in &children {
                add_usage(&mut usage, u);
            }
            if cancel.is_cancelled() {
                return Ok(done(StopReason::Cancelled, &usage));
            }
            while let Ok(s) = steer_rx.try_recv() {
                self.inject(eng, s).await;
            }
        }
    }

    async fn inject(&self, eng: &Engine, s: Steer) {
        self.push(
            eng,
            vec![Item::User {
                content: s.parts,
                checkpoint: None,
            }],
        )
        .await;
        let _ = s.ack.send(());
    }

    pub async fn set_mode(&self, mode: &str) -> Result<(), RpcError> {
        if ![
            MODE_ASK,
            MODE_AUTO,
            MODE_FULL_ACCESS,
            MODE_PLAN,
            MODE_SANDBOX,
        ]
        .contains(&mode)
        {
            return Err(RpcError::invalid_params(format!("unknown mode `{mode}`")));
        }
        if mode == MODE_SANDBOX && !codezal_exec::Sandbox::available() {
            return Err(RpcError::invalid_params(
                "this system has no sandbox for commands",
            ));
        }
        // A plan changes nothing, so nothing goes on changing files in the background either; another mode
        // reaches the subagents working there at once.
        if mode == MODE_PLAN {
            self.background.stop_all();
        } else {
            for child in self.background.children() {
                child.state.lock().await.mode = mode.into();
            }
        }
        self.state.lock().await.mode = mode.into();
        Ok(())
    }
}

/// The tool definitions a request carries: all of the session's, but `web_search` only where it has somewhere to
/// search ([`codezal_tools::websearch::route`]), and `advisor` only where the config names its model, since
/// elsewhere every call of them would fail.
fn offered(
    registry: &Registry,
    provider: &dyn Provider,
    web_search: Option<bool>,
    engine: Option<&Arc<codezal_tools::web_engine::Engine>>,
    advises: bool,
) -> Vec<ToolSpec> {
    let searches = codezal_tools::websearch::route(web_search, engine, provider.search_support())
        != codezal_tools::websearch::Route::Off;
    registry
        .specs()
        .into_iter()
        .filter(|t| searches || t.name != codezal_tools::websearch::NAME)
        .filter(|t| advises || t.name != advisor::NAME)
        .collect()
}

/// The tools every session starts with: the built-in ones, and `question` and `schedule_wakeup`, which the session
/// runs itself.
pub(crate) fn base_tools() -> Registry {
    let mut r = Registry::builtin();
    r.add(Arc::new(crate::question::QuestionTool));
    r.add(Arc::new(wake::ScheduleWakeupTool));
    r.add(Arc::new(advisor::AdvisorTool));
    r
}

/// Adds a subagent's usage to the turn's.
fn add_usage(total: &mut Usage, u: &Usage) {
    total.input_tokens += u.input_tokens;
    total.output_tokens += u.output_tokens;
    total.total_tokens = total.input_tokens + total.output_tokens;
    if let Some(r) = u.cached_read_tokens {
        *total.cached_read_tokens.get_or_insert(0) += r;
    }
    if let Some(w) = u.cached_write_tokens {
        *total.cached_write_tokens.get_or_insert(0) += w;
    }
}

fn provider_error(e: ProviderError) -> RpcError {
    match e {
        ProviderError::Auth { status, message } => RpcError::auth_required(
            "provider_auth",
            format!("the provider rejected the credentials (HTTP {status}): {message}"),
        ),
        other if other.is_context_overflow() => RpcError::internal(format!(
            "{other}. The conversation is too long for the model and summarising it did not make it fit; start a new session \
             or raise contextWindow in the config if the model's window is larger."
        )),
        other => RpcError::internal(other.to_string()),
    }
}

/// What a model call last sent the person ([`ModelEvent::TextDelta`] or [`ModelEvent::Update`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Said {
    Text,
    Update,
}

/// The note that stands for work a response cut short ended; the work is resumed, so the person is not shown it.
const INTERRUPTED_UPDATE: &str = "This part of the response was interrupted before it finished.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_advisor_is_offered_only_when_the_config_names_its_model() {
        use codezal_providers::{make_provider, ApiType, ProviderConfig};
        let registry = base_tools();
        let p = make_provider(
            ProviderConfig::with_key("p", ApiType::Chat, "http://127.0.0.1:1", "k"),
            codezal_providers::http_client(),
        );
        let advises = |named| {
            offered(&registry, p.as_ref(), None, None, named)
                .iter()
                .any(|t| t.name == advisor::NAME)
        };
        assert!(advises(true));
        assert!(!advises(false));
    }

    #[test]
    fn web_search_is_offered_only_where_the_provider_searches() {
        use codezal_providers::{make_provider, ApiType, ProviderConfig};
        let registry = Registry::builtin();
        let offers = |api, base: &str, choice| {
            let p = make_provider(
                ProviderConfig::with_key("p", api, base, "k"),
                codezal_providers::http_client(),
            );
            offered(&registry, p.as_ref(), choice, None, false)
                .iter()
                .any(|t| t.name == codezal_tools::websearch::NAME)
        };
        let other = "http://127.0.0.1:1";
        // The APIs' own endpoints have the search; another service speaking them gets it only when asked for.
        assert!(offers(
            ApiType::Anthropic,
            "https://api.anthropic.com",
            None
        ));
        assert!(offers(
            ApiType::Responses,
            "https://api.openai.com/v1",
            None
        ));
        assert!(!offers(ApiType::Anthropic, other, None));
        assert!(!offers(ApiType::Responses, other, None));
        assert!(offers(ApiType::Anthropic, other, Some(true)));
        assert!(offers(ApiType::Responses, other, Some(true)));
        // Chat Completions has none, even asked for; `false` turns it off everywhere.
        assert!(!offers(
            ApiType::Chat,
            "https://api.openai.com/v1",
            Some(true)
        ));
        assert!(!offers(
            ApiType::Anthropic,
            "https://api.anthropic.com",
            Some(false)
        ));
        let p = make_provider(
            ProviderConfig::with_key("p", ApiType::Chat, other, "k"),
            codezal_providers::http_client(),
        );
        assert_eq!(
            offered(&registry, p.as_ref(), Some(true), None, false).len() + 1,
            registry.specs().len()
        );
        // A search engine in the config gives every provider the search, unless `webSearch` turns it off.
        let engine = Arc::new(codezal_tools::web_engine::Engine::brave(None));
        let searches = |choice| {
            offered(&registry, p.as_ref(), choice, Some(&engine), false)
                .iter()
                .any(|t| t.name == codezal_tools::websearch::NAME)
        };
        assert!(searches(None));
        assert!(!searches(Some(false)));
    }

    #[test]
    fn only_a_session_its_client_wakes_is_told_to_wait_off_the_turn() {
        let home = tempfile::tempdir().unwrap();
        let eng = Engine::new(crate::Config::for_tests(home.path()), None).unwrap();
        let mut s = Session::new(
            "s".into(),
            PathBuf::from("/tmp"),
            vec![],
            None,
            MODE_ASK.into(),
        );
        let told = |s: &Session, wakes| {
            s.system_prompt(&eng, false, wakes, false)
                .contains(crate::prompt::WAITING)
        };
        assert!(told(&s, true));
        assert!(!told(&s, false), "nothing would wake it");
        s.parent = Some("p".into());
        assert!(!told(&s, true), "a subagent's turn is its parent's call");
    }

    #[test]
    fn only_a_session_its_client_shows_pictures_to_is_told_to_show_them() {
        let home = tempfile::tempdir().unwrap();
        let eng = Engine::new(crate::Config::for_tests(home.path()), None).unwrap();
        let mut s = Session::new(
            "s".into(),
            PathBuf::from("/tmp"),
            vec![],
            None,
            MODE_ASK.into(),
        );
        let told = |s: &Session, pictures| {
            s.system_prompt(&eng, false, false, pictures)
                .contains(crate::prompt::PICTURES)
        };
        assert!(told(&s, true));
        assert!(!told(&s, false), "a terminal shows none");
        s.parent = Some("p".into());
        assert!(
            !told(&s, true),
            "a subagent answers the model that called it"
        );
    }

    #[tokio::test]
    async fn a_turn_that_panics_frees_the_session() {
        let s = Arc::new(Session::new(
            "s".into(),
            PathBuf::from("/tmp"),
            vec![],
            None,
            MODE_ASK.into(),
        ));
        let _start = s.begin_turn().unwrap();
        assert!(s.is_running());
        let held = s.clone();
        let panicked = tokio::spawn(async move {
            let _turn = EndTurn(&held);
            panic!("a bug in a turn");
        })
        .await;
        assert!(panicked.is_err());
        assert!(!s.is_running());
        assert!(s.begin_turn().is_ok());
    }

    #[tokio::test]
    async fn a_review_turn_ends_with_its_turn_and_leaves_the_mode() {
        let s = Arc::new(Session::new(
            "s".into(),
            PathBuf::from("/tmp"),
            vec![],
            None,
            MODE_ASK.into(),
        ));
        // Outside a turn there is nothing to mark.
        s.set_read_only_turn();
        assert!(!s.read_only_turn());
        let _start = s.begin_turn().unwrap();
        s.set_read_only_turn();
        assert!(s.read_only_turn());
        drop(EndTurn(&s));
        assert!(!s.read_only_turn());
        let _next = s.begin_turn().unwrap();
        assert!(!s.read_only_turn());
        assert_eq!(s.state.lock().await.mode, MODE_ASK);
    }

    #[tokio::test]
    async fn init_and_review_become_instructions_and_only_review_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(Session::new(
            "s".into(),
            dir.path().to_path_buf(),
            vec![],
            None,
            MODE_ASK.into(),
        ));
        let text = |t: &str| vec![Part::Text { text: t.into() }];
        let first = |parts: &[Part]| match &parts[0] {
            Part::Text { text } => text.clone(),
            Part::Image { .. } | Part::Document { .. } => unreachable!(),
        };
        let _start = s.begin_turn().unwrap();
        let mut parts = text("/init the release steps");
        s.expand_command(&mut parts).await.unwrap();
        assert!(first(&parts).contains("AGENTS.md"));
        assert!(first(&parts).ends_with("The user adds: the release steps"));
        assert!(!s.read_only_turn());
        // Outside a repository there is no diff: a bare /review is refused, one that says what to look at is not.
        let mut parts = text("/review");
        assert!(s.expand_command(&mut parts).await.is_err());
        assert!(!s.read_only_turn());
        let mut parts = text("/review the parser in src/parse.rs");
        s.expand_command(&mut parts).await.unwrap();
        assert!(first(&parts).contains("focus on: the parser in src/parse.rs"));
        assert!(s.read_only_turn());
        // Any other message is left as it is.
        let mut parts = text("/reviewer please");
        s.expand_command(&mut parts).await.unwrap();
        assert_eq!(first(&parts), "/reviewer please");
    }
}
