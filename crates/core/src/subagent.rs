//! The `subagent` tool: the model hands a task to another agent, which works on it in a session of its own and
//! returns its final answer as the tool's result.
//!
//! A subagent runs in the foreground: the tool call lasts until it is done. An ACP agent cannot start a turn by
//! itself, so an answer arriving after the turn ended would have nowhere to go. Its session is a normal session
//! file naming its parent, with an empty history: it sees only the prompt it was given. It gets the parent's
//! tools (narrowed by its definition) except `subagent` itself, so subagents do not start subagents. It asks
//! permission in the parent's current mode, starting from the parent's "always allow" answers; answers given for
//! it stay with it. Its tool calls and permission questions reach the client under the parent session, with ids
//! below the parent's call and `_meta.codezal.parentToolCallId`, so a client that knows only the parent session
//! still shows them; its text does not, since only its last message is the answer. A client that wants the whole
//! work asks for it: the call is marked `_meta.codezal.subagent`, with `subagentSessionId` once the subagent has a
//! session, and `_codezal/session/history` gives that session's history.
//!
//! With `isolation: "worktree"` the subagent works in a git worktree of its own ([`worktree`]), which its session
//! keeps as its folder, so a follow-up works there too. With `background: true` it runs after the call returns,
//! and its answer comes back as news ([`background`]); for a client that cannot be woken for it, it runs in the
//! foreground as before.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};

use codezal_protocol::{
    ContentBlock, PromptResponse, QuestionRequest, QuestionResponse, RequestPermissionRequest,
    RequestPermissionResponse, RpcError, SessionNotification, SessionUpdate, StopReason,
    ToolCallStatus, ToolCallUpdate, ToolKind,
};
use codezal_providers::{Item, ToolSpec};
use codezal_store::Record;
use codezal_tools::{parse_args, Registry, Tool, ToolContext, ToolOutput};
use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::agents::{self, Agent};
use crate::session::{Session, ToolCallItem};
use crate::{Asking, Client, Engine};

mod background;
mod worktree;

pub(crate) use background::{Background, NOTE as BACKGROUND_NOTE};

pub const NAME: &str = "subagent";
/// Most subagents running at once from one response; more wait for a free place.
pub const MAX_TOGETHER: usize = 4;
/// Longest answer given back to the parent, as for other tool outputs.
const MAX_ANSWER_BYTES: usize = 50 * 1024;
const DEFAULT_AGENT: &str = "general";
/// How a subagent's answer starts its last line, which names its session so the model can continue it.
const FOOTER: &str = "session_id: ";

fn footer(id: &str) -> String {
    format!("{FOOTER}{id} (pass it to continue this subagent)")
}

/// The subagent session a `subagent` call's output names in its last line.
pub fn session_in_output(output: &str) -> Option<&str> {
    output
        .lines()
        .last()?
        .strip_prefix(FOOTER)?
        .split_whitespace()
        .next()
}

/// `_meta` for a call of the `subagent` tool, None for any other: a client can then draw it as a subagent rather
/// than as one more tool, and fetch its work from `session` (`_codezal/session/history`) once there is one.
pub fn call_meta(name: &str, session: Option<&str>) -> Option<Value> {
    if name != NAME {
        return None;
    }
    let mut meta = json!({ "codezal": { "subagent": true } });
    if let Some(s) = session {
        set_codezal(&mut meta, "subagentSessionId", json!(s));
    }
    Some(meta)
}

/// Sets `key` in the `codezal` object of a `_meta` value built here, which always has one.
fn set_codezal(meta: &mut Value, key: &str, value: Value) {
    if let Some(fields) = meta.get_mut("codezal").and_then(Value::as_object_mut) {
        fields.insert(key.to_string(), value);
    }
}

/// The tool as the model sees it. Running it needs the engine and the client, so the session runs it itself
/// ([`Session::run_subagent`]); this only describes it.
pub struct SubagentTool {
    cwd: PathBuf,
    home: PathBuf,
}

impl SubagentTool {
    pub fn new(cwd: &Path, home: &Path) -> SubagentTool {
        SubagentTool {
            cwd: cwd.into(),
            home: home.into(),
        }
    }
}

#[async_trait::async_trait]
impl Tool for SubagentTool {
    fn spec(&self) -> ToolSpec {
        // Read each time, like the skills in the system prompt, so a definition added during a session is offered.
        let list: Vec<String> = agents::agents(&self.cwd, &self.home)
            .iter()
            .map(|a| format!("- {}: {}", a.name, a.description))
            .collect();
        ToolSpec {
            name: NAME.into(),
            description: format!(
                "Hand a task to a subagent, which works on it with its own context and tools and returns its \
                 final answer to you (not to the user). Use it for a search or investigation that would fill your \
                 context with material you will not need afterwards, or for independent tasks: several subagent \
                 calls in one response run at the same time. The subagent sees nothing of this conversation, so \
                 the prompt must say everything it needs: the goal, what you already know, where to look, and \
                 what to return. Check its answer before relying on it. With isolation `worktree` it changes \
                 files in a git worktree of its own, on a branch made from the last commit (without uncommitted \
                 changes), so they stay apart from the user's and from other subagents' until you merge them; its \
                 answer names the branch and the files.\n\nAgents:\n{}",
                list.join("\n")
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "agent": {"type": "string", "description": "Which agent to use; `general` when left out."},
                    "description": {"type": "string", "description": "A label of 3-5 words for the task, shown to the user."},
                    "prompt": {"type": "string", "description": "The whole task for the subagent."},
                    "session_id": {"type": "string", "description": "Continue an earlier subagent of this conversation with a follow-up, from the session_id its answer ended with."},
                    "isolation": {"type": "string", "enum": ["worktree"], "description": "`worktree`: work in a git worktree and branch of its own. For changes that could clash with others' or that you want to look over before they reach the user's folder."},
                    "background": {"type": "boolean", "description": "Return at once and let the subagent work while you and the user go on; its answer comes to you as a message when it finishes. For long work you do not need the answer of right away. It cannot ask the user anything, so what needs permission is refused."}
                },
                "required": ["description", "prompt"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Other
    }
    fn needs_permission(&self) -> bool {
        // The subagent's own tools ask.
        false
    }
    fn title(&self, args: &Value) -> String {
        let agent = args
            .get("agent")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_AGENT);
        match args.get("description").and_then(Value::as_str) {
            Some(d) => format!("{agent} · {d}"),
            None => agent.to_string(),
        }
    }
    async fn run(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput::error("subagent calls are run by the session")
    }
}

#[derive(Deserialize)]
struct Args {
    agent: Option<String>,
    description: String,
    prompt: String,
    session_id: Option<String>,
    isolation: Option<String>,
    background: Option<bool>,
}

/// Passes a subagent's tool calls and permission questions to the parent's client, under the parent session.
struct ChildClient {
    inner: Arc<dyn Client>,
    session_id: String,
    call_id: String,
    lock: Arc<Mutex<()>>,
}

impl ChildClient {
    fn id(&self, child_call: &str) -> String {
        format!("{}/{child_call}", self.call_id)
    }
    fn meta(&self) -> Value {
        json!({ "codezal": { "parentToolCallId": self.call_id } })
    }
}

#[async_trait::async_trait]
impl Client for ChildClient {
    fn notify(&self, n: SessionNotification) {
        let update = match n.update {
            SessionUpdate::ToolCall(mut t) => {
                t.tool_call_id = self.id(&t.tool_call_id);
                // A command that only looks stays marked as one under the parent's call.
                let looks = t
                    .meta
                    .as_ref()
                    .and_then(|m| m.pointer("/codezal/looksOnly"))
                    .cloned();
                let mut meta = self.meta();
                if let Some(l) = looks {
                    set_codezal(&mut meta, "looksOnly", l);
                }
                t.meta = Some(meta);
                SessionUpdate::ToolCall(t)
            }
            SessionUpdate::ToolCallUpdate(mut u) => {
                u.tool_call_id = self.id(&u.tool_call_id);
                u.meta = Some(self.meta());
                SessionUpdate::ToolCallUpdate(u)
            }
            // Its text, plans, title and usage belong to its own session; the answer comes back as the result.
            _ => return,
        };
        self.inner.notify(SessionNotification {
            session_id: self.session_id.clone(),
            update,
        });
    }

    async fn request_permission(
        &self,
        mut req: RequestPermissionRequest,
    ) -> Result<RequestPermissionResponse, RpcError> {
        req.session_id = self.session_id.clone();
        req.tool_call.tool_call_id = self.id(&req.tool_call.tool_call_id);
        // Why the question is asked stays with it under the parent's call.
        let reason = req
            .tool_call
            .meta
            .as_ref()
            .and_then(|m| m.pointer("/codezal/askReason"))
            .cloned();
        let mut meta = self.meta();
        if let Some(r) = reason {
            set_codezal(&mut meta, "askReason", r);
        }
        req.tool_call.meta = Some(meta);
        let _one_at_a_time = self.lock.lock().await;
        self.inner.request_permission(req).await
    }

    fn asking(&self) -> Asking {
        self.inner.asking()
    }

    async fn question(&self, mut req: QuestionRequest) -> Result<QuestionResponse, RpcError> {
        req.session_id = self.session_id.clone();
        req.tool_call_id = self.id(&req.tool_call_id);
        req.meta = Some(self.meta());
        // One at a time with the permission questions too: the person answers one thing at once.
        let _one_at_a_time = self.lock.lock().await;
        self.inner.question(req).await
    }
}

/// The client of a subagent run out of sight: it is told nothing and refuses whatever would be asked.
struct Unseen;

#[async_trait::async_trait]
impl Client for Unseen {
    fn notify(&self, _n: SessionNotification) {}
    async fn request_permission(
        &self,
        _req: RequestPermissionRequest,
    ) -> Result<RequestPermissionResponse, RpcError> {
        Err(RpcError::invalid_request("nobody is asked here"))
    }
}

/// The parent's tools a subagent gets: all of them or those its definition names, never `subagent`, and never
/// `schedule_wakeup`: a subagent's work ends with its answer, and nothing wakes it after.
fn child_registry(parent: &Registry, agent: &Agent) -> Registry {
    let mut r = Registry::default();
    for name in parent.names() {
        if name == NAME || name == crate::session::wake::NAME {
            continue;
        }
        if agent.tools.as_ref().is_some_and(|t| !t.contains(&name)) {
            continue;
        }
        if let Some(tool) = parent.get(&name) {
            r.add(tool);
        }
    }
    if let Some(wanted) = &agent.tools {
        let have = r.names();
        let missing: Vec<&str> = wanted
            .iter()
            .filter(|w| {
                !have.contains(w) && w.as_str() != NAME && w.as_str() != crate::session::wake::NAME
            })
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            tracing::warn!(
                "agent `{}` names tools this session does not have: {}",
                agent.name,
                missing.join(", ")
            );
        }
    }
    r
}

/// Narrows a subagent session opened on its own (`session/load` of its id) to what its agent allows: its
/// instructions, and its tools once the session's MCP servers have joined.
pub(crate) fn narrow(s: &Session) {
    if let Some(agent) = &s.agent {
        let narrowed = child_registry(&s.registry(), agent);
        if let Ok(mut r) = s.registry.lock() {
            *r = narrowed;
        }
    }
}

/// The text of the model's last answer: the assistant messages after its last tool result or user message.
pub(crate) fn final_answer(items: &[Item]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for item in items.iter().rev() {
        match item {
            Item::Assistant { text } => parts.push(text),
            Item::Reasoning { .. } => {}
            _ => break,
        }
    }
    parts.reverse();
    let text = parts.join("\n").trim().to_string();
    if text.len() <= MAX_ANSWER_BYTES {
        return text;
    }
    let mut end = MAX_ANSWER_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[… {} more bytes not shown]",
        &text[..end],
        text.len() - end
    )
}

/// Runs a subagent's turn. Boxed: a turn runs tools, one of which runs this turn, and a future cannot hold
/// itself.
fn run_child<'a>(
    child: &'a Arc<Session>,
    eng: &'a Arc<Engine>,
    client: &'a Arc<dyn Client>,
    start: crate::session::TurnStart,
    prompt: String,
) -> BoxFuture<'a, Result<PromptResponse, RpcError>> {
    Box::pin(async move {
        child
            .run_prompt(eng, client, start, vec![ContentBlock::text(prompt)])
            .await
    })
}

impl Session {
    /// A subagent session of this one, ready to run as `agent`.
    async fn make_child(
        &self,
        eng: &Engine,
        id: String,
        items: Vec<Item>,
        title: Option<String>,
        agent: Agent,
        cwd: PathBuf,
    ) -> Arc<Session> {
        let model = match &agent.model {
            Some(m) if eng.knows_model(m) => Some(eng.qualify_model(m)),
            Some(m) => {
                tracing::warn!(
                    "agent `{}` asks for model `{m}`, which no connected provider offers; it uses the session's",
                    agent.name
                );
                None
            }
            None => None,
        };
        let parent_model = self.state.lock().await.model.clone();
        let mut s = Session::new(id.clone(), cwd, items, title, String::new());
        s.state.get_mut().model = model.or(parent_model);
        s.parent = Some(self.id.clone());
        s.jobs = self.jobs.clone();
        s.registry = StdMutex::new(child_registry(&self.registry(), &agent));
        s.direct_tools = self.direct_tools.clone();
        s.agent = Some(agent);
        let s = Arc::new(s);
        self.children.lock().await.insert(id, s.clone());
        s
    }

    /// The subagent to run for a call: a new one, or the earlier one it names. With it, what the parent is told
    /// of its worktree before the answer, if it got one.
    async fn child_for(
        &self,
        eng: &Engine,
        args: &Args,
    ) -> Result<(Arc<Session>, Option<String>), String> {
        let all = agents::agents(&self.cwd, eng.home());
        let agent = |name: &str| {
            all.iter().find(|a| a.name == name).cloned().ok_or_else(|| {
                let names: Vec<&str> = all.iter().map(|a| a.name.as_str()).collect();
                format!(
                    "there is no agent named `{name}`; the agents are: {}",
                    names.join(", ")
                )
            })
        };
        let Some(id) = &args.session_id else {
            let agent = agent(args.agent.as_deref().unwrap_or(DEFAULT_AGENT))?;
            let id = uuid::Uuid::new_v4().to_string();
            let (cwd, note) = match args.isolation.as_deref() {
                None => (self.cwd.clone(), None),
                Some("worktree") => {
                    // Making one writes in the repository, which a plan or a review may not.
                    if self.read_only_turn()
                        || self.state.lock().await.mode == crate::config::MODE_PLAN
                    {
                        return Err(
                            "a worktree cannot be made while planning or reviewing, which change nothing"
                                .into(),
                        );
                    }
                    let made = worktree::make(&self.cwd, &id).await?;
                    (made.cwd, made.note)
                }
                Some(other) => {
                    return Err(format!(
                        "isolation `{other}` is not known; the only one is `worktree`"
                    ))
                }
            };
            eng.store
                .create(&id, &cwd, Some(&self.id), Some(&agent.name))
                .map_err(|e| format!("cannot start the subagent's session: {e:#}"))?;
            let title = args.description.trim().to_string();
            if let Err(e) = eng.store.append(
                &id,
                &[Record::Title {
                    title: title.clone(),
                }],
            ) {
                tracing::error!("session {id}: cannot write title: {e:#}");
            }
            let child = self
                .make_child(eng, id, vec![], Some(title), agent, cwd)
                .await;
            return Ok((child, note));
        };
        if let Some(child) = self.children.lock().await.get(id).cloned() {
            // Its worktree, removed when it changed nothing, is not there to go on in.
            if !child.cwd.is_dir() {
                return Err(format!(
                    "`{id}` worked in {}, which is gone; start a new subagent instead",
                    child.cwd.display()
                ));
            }
            return Ok((child, None));
        }
        // A subagent of this conversation from before it was loaded again. It runs as the agent it was started
        // as, whatever the call says: continuing an `explore` subagent must not give it tools to write with.
        let data = eng
            .store
            .load(id)
            .ok()
            .flatten()
            .filter(|d| d.parent.as_deref() == Some(self.id.as_str()))
            .ok_or_else(|| format!("`{id}` is not a subagent session of this conversation"))?;
        let agent = agent(data.agent.as_deref().ok_or_else(|| {
            format!("`{id}` does not say which agent it ran as; start a new subagent instead")
        })?)?;
        // It works where it worked before: in its worktree, if it had one.
        if !data.cwd.is_dir() {
            return Err(format!(
                "`{id}` worked in {}, which is gone; start a new subagent instead",
                data.cwd.display()
            ));
        }
        let mut items = data.items;
        codezal_providers::history::close_dangling_calls(&mut items);
        let child = self
            .make_child(eng, data.id, items, data.title, agent, data.cwd)
            .await;
        // Its own total goes on from what it had, as the parent's does when it is loaded.
        child.state.lock().await.spent = data.spent;
        Ok((child, None))
    }

    /// Runs `prompt` in a new subagent session of this one, as the built-in read-only agent and out of the
    /// client's sight: nothing it does is told and it asks nothing, so it can run beside the session's own turn.
    /// Gives its last answer. Its session is kept like any subagent's, which leaves it out of the list.
    pub(crate) async fn run_hidden(
        &self,
        eng: &Arc<Engine>,
        title: &str,
        prompt: String,
        steps: u32,
    ) -> Result<String, String> {
        let mut agent = agents::reader().ok_or("there is no read-only agent")?;
        agent.steps = Some(steps);
        let id = uuid::Uuid::new_v4().to_string();
        eng.store
            .create(&id, &self.cwd, Some(&self.id), Some(&agent.name))
            .map_err(|e| format!("cannot start the session: {e:#}"))?;
        if let Err(e) = eng.store.append(
            &id,
            &[Record::Title {
                title: title.to_string(),
            }],
        ) {
            tracing::error!("session {id}: cannot write title: {e:#}");
        }
        let child = self
            .make_child(
                eng,
                id,
                vec![],
                Some(title.to_string()),
                agent,
                self.cwd.clone(),
            )
            .await;
        {
            let parent = self.state.lock().await;
            let mut st = child.state.lock().await;
            st.mode = crate::config::MODE_PLAN.to_string();
            st.thinking = parent.thinking.clone();
        }
        let start = child
            .begin_turn_with(CancellationToken::new())
            .map_err(|e| e.message)?;
        child.set_read_only_turn();
        let client: Arc<dyn Client> = Arc::new(Unseen);
        let result = run_child(&child, eng, &client, start, prompt).await;
        let spent = child.state.lock().await.spent;
        self.add_spent(eng, spent).await;
        self.used_by_child(&result);
        self.children.lock().await.remove(&child.id);
        let answer = final_answer(&child.state.lock().await.items);
        match result {
            Ok(r) if matches!(r.stop_reason, StopReason::EndTurn | StopReason::MaxTokens) => {
                Ok(answer)
            }
            Ok(r) => Err(format!("it stopped: {:?}", r.stop_reason)),
            Err(e) => Err(e.message),
        }
    }

    /// Runs a `subagent` call: sets up or finds the subagent, runs its turn and returns its last answer.
    pub(crate) async fn run_subagent(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        c: &ToolCallItem,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let args: Args = match parse_args(&c.arguments)
            .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
        {
            Ok(a) => a,
            Err(e) => return ToolOutput::error(format!("invalid arguments: {e}")),
        };
        if args.prompt.trim().is_empty() {
            return ToolOutput::error("the prompt is empty");
        }
        // In the background only where the client starts a turn for its answer; elsewhere (`codezal exec`, which
        // ends with its turn) it runs here, and the model is told why it waited.
        let asked_background = args.background == Some(true);
        let parent = if asked_background && client.wakes() {
            if self.background.running() >= background::MAX_RUNNING {
                return ToolOutput::error(format!(
                    "{} subagents already work in the background, the most there may be; wait for one to finish \
                     or run this one in the foreground",
                    background::MAX_RUNNING
                ));
            }
            match eng.session(&self.id) {
                Some(p) => Some(Arc::downgrade(&p)),
                None => return ToolOutput::error("the session is not open"),
            }
        } else {
            None
        };
        let (child, mut before) = match self.child_for(eng, &args).await {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(e),
        };
        // Never wider than the parent: its mode now, and what the parent allowed so far.
        {
            let parent = self.state.lock().await;
            let mut st = child.state.lock().await;
            st.mode = parent.mode.clone();
            st.person_asked = Some(parent.person_requests());
            // It thinks as hard as the session that gave it the task was told to.
            st.thinking = parent.thinking.clone();
            st.always_allow.extend(parent.always_allow.iter().cloned());
            for r in &parent.allowed_commands {
                if !st.allowed_commands.contains(r) {
                    st.allowed_commands.push(r.clone());
                }
            }
            for site in &parent.allowed_sites {
                if !st.allowed_sites.contains(site) {
                    st.allowed_sites.push(site.clone());
                }
            }
            for f in &parent.allowed_folders {
                if !st.allowed_folders.contains(f) {
                    st.allowed_folders.push(f.clone());
                }
            }
        }
        // A background run outlives the turn, so the turn's stop does not reach it; closing the session does.
        let stop = match parent {
            Some(_) => self.wake.closing(),
            None => cancel.child_token(),
        };
        let Ok(start) = child.begin_turn_with(stop.clone()) else {
            return ToolOutput::error(format!(
                "subagent {} is already working on another task",
                child.id
            ));
        };
        // A review's subagents may not change files either.
        if self.read_only_turn() {
            child.set_read_only_turn();
        }
        client.notify(SessionNotification {
            session_id: self.id.clone(),
            update: SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                tool_call_id: c.call_id.clone(),
                status: Some(ToolCallStatus::InProgress),
                meta: call_meta(NAME, Some(&child.id)),
                ..Default::default()
            }),
        });
        let spent_before = child.state.lock().await.spent;
        if let Some(parent) = parent {
            self.background.started(&c.call_id, stop, &child);
            let (eng, call_id, cwd) = (eng.clone(), c.call_id.clone(), self.cwd.clone());
            let description = args.description.trim().to_string();
            let named = footer(&child.id);
            let prompt = format!("{}{}", background::TOLD, args.prompt);
            tokio::spawn(async move {
                let client: Arc<dyn Client> = Arc::new(background::Behind);
                let result = run_child(&child, &eng, &client, start, prompt).await;
                let spent = child.state.lock().await.spent - spent_before;
                // A session closed meanwhile is told nothing; the answer stays in the subagent's session.
                if let Some(parent) = parent.upgrade() {
                    parent.used_by_child(&result);
                }
                let out = outcome(&eng, &cwd, &child, result, before).await;
                let Some(parent) = parent.upgrade() else {
                    return;
                };
                parent.add_spent(&eng, spent).await;
                let failed = if out.is_error {
                    " (it did not finish)"
                } else {
                    ""
                };
                parent.background.finished(
                    &call_id,
                    format!(
                        "{BACKGROUND_NOTE}{description}{failed}. Its answer follows; the subagent wrote it, not \
                         the user.]\n{}",
                        out.text
                    ),
                );
            });
            return ToolOutput::ok(format!(
                "The subagent works in the background. Its answer will come to you as a message when it \
                 finishes; go on meanwhile, and do not wait or poll for it.\n\n{}",
                named
            ));
        }
        if asked_background {
            before = Some(
                before.map_or(String::new(), |b| format!("{b} "))
                    + "It ran in the foreground: this client cannot be told when a background subagent finishes.",
            );
        }
        let child_client: Arc<dyn Client> = Arc::new(ChildClient {
            inner: client.clone(),
            session_id: self.id.clone(),
            call_id: c.call_id.clone(),
            lock: self.permission_lock.clone(),
        });
        let result = run_child(&child, eng, &child_client, start, args.prompt).await;
        // What the subagent's calls cost is the parent's too; a continued subagent adds only this run's.
        let spent = child.state.lock().await.spent - spent_before;
        self.add_spent(eng, spent).await;
        self.used_by_child(&result);
        outcome(eng, &self.cwd, &child, result, before).await
    }
}

/// What a subagent's run gives its parent: its last answer, what became of its worktree, and how it stopped if it
/// did not finish, ending with the line that names its session.
async fn outcome(
    eng: &Engine,
    parent_cwd: &Path,
    child: &Session,
    result: Result<PromptResponse, RpcError>,
    before: Option<String>,
) -> ToolOutput {
    let mut answer = final_answer(&child.state.lock().await.items);
    // Where its changes are when it worked in a worktree, said after the answer, which may speak of them.
    let after = if child.cwd == parent_cwd {
        None
    } else {
        worktree::after_run(parent_cwd, &child.cwd).await
    };
    let told: Vec<String> = before.into_iter().chain(after).collect();
    if !told.is_empty() {
        let told = format!("[{}]", told.join(" "));
        answer = if answer.is_empty() {
            told
        } else {
            format!("{answer}\n\n{told}")
        };
    }
    let footer = footer(&child.id);
    let problem = match result {
        Ok(r) => match r.stop_reason {
            StopReason::EndTurn | StopReason::MaxTokens => None,
            StopReason::Cancelled => Some("The subagent was cancelled.".to_string()),
            StopReason::MaxTurnRequests => Some(format!(
                "The subagent stopped after {} model calls without finishing.",
                child.step_limit(eng)
            )),
            StopReason::Refusal => Some("The model refused the subagent's task.".into()),
            #[allow(unreachable_patterns)]
            other => Some(format!("The subagent stopped: {other:?}.")),
        },
        Err(e) => Some(format!("The subagent failed: {}", e.message)),
    };
    match problem {
        None if answer.is_empty() => ToolOutput::ok(format!(
            "(The subagent finished without an answer.)\n\n{footer}"
        )),
        None => ToolOutput::ok(format!("{answer}\n\n{footer}")),
        Some(p) if answer.is_empty() => ToolOutput::error(format!("{p}\n\n{footer}")),
        Some(p) => ToolOutput::error(format!("{p} Its last message:\n\n{answer}\n\n{footer}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_the_text_after_the_last_tool_result() {
        let items = vec![
            Item::user_text("go"),
            Item::Assistant {
                text: "looking".into(),
            },
            Item::ToolCall {
                call_id: "a".into(),
                name: "read".into(),
                arguments: "{}".into(),
            },
            Item::ToolResult {
                call_id: "a".into(),
                output: "x".into(),
                is_error: false,
                images: vec![],
            },
            Item::Reasoning {
                text: String::new(),
                signature: Some("s".into()),
                redacted: None,
            },
            Item::Assistant {
                text: "Found it".into(),
            },
            Item::Assistant {
                text: "in a.rs".into(),
            },
        ];
        assert_eq!(final_answer(&items), "Found it\nin a.rs");
        assert_eq!(final_answer(&items[..4]), "");
        let long = vec![Item::Assistant {
            text: "é".repeat(MAX_ANSWER_BYTES),
        }];
        assert!(final_answer(&long).contains("more bytes not shown"));
    }

    /// A client that takes questions and keeps what it was asked.
    struct Asked(StdMutex<Vec<QuestionRequest>>);

    #[async_trait::async_trait]
    impl Client for Asked {
        fn notify(&self, _n: SessionNotification) {}
        async fn request_permission(
            &self,
            _req: RequestPermissionRequest,
        ) -> Result<RequestPermissionResponse, RpcError> {
            Err(RpcError::internal("not asked here"))
        }
        fn asking(&self) -> Asking {
            Asking::Questions
        }
        async fn question(&self, req: QuestionRequest) -> Result<QuestionResponse, RpcError> {
            self.0.lock().unwrap().push(req);
            Ok(QuestionResponse::Cancelled)
        }
    }

    struct Told(StdMutex<Vec<SessionNotification>>);

    #[async_trait::async_trait]
    impl Client for Told {
        fn notify(&self, n: SessionNotification) {
            self.0.lock().unwrap().push(n);
        }
        async fn request_permission(
            &self,
            _req: RequestPermissionRequest,
        ) -> Result<RequestPermissionResponse, RpcError> {
            Err(RpcError::internal("not asked here"))
        }
    }

    #[test]
    fn a_subagents_command_that_only_looks_keeps_its_mark_under_the_parents_call() {
        let parent = Arc::new(Told(StdMutex::new(Vec::new())));
        let child = ChildClient {
            inner: parent.clone(),
            session_id: "parent".into(),
            call_id: "call".into(),
            lock: Arc::new(Mutex::new(())),
        };
        for (id, meta) in [
            ("a", Some(json!({"codezal": {"looksOnly": true}}))),
            ("b", None),
        ] {
            child.notify(SessionNotification {
                session_id: "child".into(),
                update: SessionUpdate::ToolCall(codezal_protocol::ToolCall {
                    tool_call_id: id.into(),
                    title: "ls".into(),
                    kind: None,
                    status: None,
                    content: vec![],
                    locations: vec![],
                    raw_input: None,
                    raw_output: None,
                    meta,
                }),
            });
        }
        let metas: Vec<Option<Value>> = parent
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|n| match &n.update {
                SessionUpdate::ToolCall(t) => t.meta.clone(),
                u => panic!("{u:?}"),
            })
            .collect();
        assert_eq!(
            metas,
            [
                Some(json!({"codezal": {"parentToolCallId": "call", "looksOnly": true}})),
                Some(json!({"codezal": {"parentToolCallId": "call"}}))
            ]
        );
    }

    #[tokio::test]
    async fn a_subagents_question_reaches_the_parent_under_its_call() {
        let parent = Arc::new(Asked(StdMutex::new(Vec::new())));
        let child = ChildClient {
            inner: parent.clone(),
            session_id: "parent".into(),
            call_id: "call".into(),
            lock: Arc::new(Mutex::new(())),
        };
        assert_eq!(child.asking(), Asking::Questions);
        let req = QuestionRequest {
            session_id: "child".into(),
            tool_call_id: "q1".into(),
            questions: vec![],
            meta: None,
        };
        assert_eq!(child.question(req).await, Ok(QuestionResponse::Cancelled));
        let asked = parent.0.lock().unwrap();
        assert_eq!(asked[0].session_id, "parent");
        assert_eq!(asked[0].tool_call_id, "call/q1");
        assert_eq!(
            asked[0].meta,
            Some(json!({"codezal": {"parentToolCallId": "call"}}))
        );
    }

    #[test]
    fn a_subagent_gets_the_tools_its_agent_names_but_never_subagent_or_an_alarm() {
        let tmp = tempfile::tempdir().unwrap();
        let mut parent = crate::session::base_tools();
        parent.add(Arc::new(SubagentTool::new(tmp.path(), tmp.path())));
        let all = agents::agents(tmp.path(), tmp.path());
        let general = all.iter().find(|a| a.name == "general").unwrap();
        let names = child_registry(&parent, general).names();
        assert!(names.contains(&"bash".to_string()));
        assert!(!names.contains(&NAME.to_string()));
        assert!(!names.contains(&crate::session::wake::NAME.to_string()));
        let explore = all.iter().find(|a| a.name == "explore").unwrap();
        assert_eq!(
            child_registry(&parent, explore).names(),
            ["read", "grep", "find", "ls"]
        );
    }
}
