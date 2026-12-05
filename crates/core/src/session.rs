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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};

use codezal_protocol::{
    ContentBlock, Cost, PermissionOption, PermissionOutcome, PromptResponse,
    RequestPermissionRequest, RpcError, SessionNotification, SessionUpdate, StopReason, ToolCall,
    ToolCallContent, ToolCallStatus, ToolCallUpdate, ToolKind, Usage,
};
use codezal_providers::{
    FinishReason, Item, ModelEvent, ModelRequest, Part, Provider, ProviderError, SearchSupport,
    ToolSpec,
};
use codezal_store::Record;
use codezal_tools::command::{self, Rule};
use codezal_tools::{parse_args, Approval, Registry, SessionModel, Tool, ToolContext, ToolOutput};
use futures::StreamExt;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_util::sync::CancellationToken;

use crate::config::{MODE_ASK, MODE_FULL_ACCESS, MODE_PLAN};
use crate::convert::{clip, title_from};
use crate::folders::{self, Folders};
use crate::prices::Tokens;
use crate::snapshot::{CaptureError, Snapshots};
use crate::{Client, Engine};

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
    /// Instruction files below the working directory already given to the model with a file read.
    pub nested_instructions: HashSet<PathBuf>,
    /// What the last rewind took away, until the next message: [`Session::redo`] puts it back.
    pub redo: Option<Redo>,
    /// What the session's model calls have cost, in US dollars, its subagents' included; only calls whose
    /// model's price is known count.
    pub spent: f64,
}

/// The history and files as they were before a rewind.
#[derive(Debug, Clone)]
pub struct Redo {
    items: Vec<Item>,
    /// The snapshot of the files taken just before the rewind put older ones back, and the files it changed;
    /// `None` when it left the files alone.
    files: Option<(String, Vec<String>)>,
}

/// A message of the user's that the session can go back to.
#[derive(Debug, Clone, PartialEq)]
pub struct Checkpoint {
    /// Its place in the history.
    pub index: usize,
    pub text: String,
    /// Whether the files can be put back as they were before it.
    pub files: bool,
}

/// What branching gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Forked {
    /// The branch's session id.
    pub id: String,
    /// The message branched at, for the user to send again or change.
    pub text: String,
}

/// What a rewind did.
#[derive(Debug, Clone, PartialEq)]
pub struct Rewound {
    /// The message gone back to, for the user to send again or change.
    pub text: String,
    /// The files written back or deleted, relative to the repository's folder.
    pub paths: Vec<String>,
}

/// Frees a session's turn when the turn ends, however it ends. Without it a turn that panicked would leave the
/// session refusing every later prompt as "already running".
struct EndTurn<'a>(&'a Session);

impl Drop for EndTurn<'_> {
    fn drop(&mut self) {
        self.0.end_turn();
    }
}

/// What a call needs allowed in the asking mode.
#[derive(Debug, Default)]
struct Request {
    /// The tool's own approval, when the tool is asked about at all.
    tool: Option<Approval>,
    /// Places outside the working folder it reaches, as [`folders::real`] paths.
    outside: Vec<PathBuf>,
    /// Whether it names a place that cannot be known before it runs (`$HOME/x`).
    unknown: bool,
}

/// What answering "always allow" remembers: the tool, rules for shell commands, a site to fetch from, folders
/// outside the working one.
#[derive(Debug, Default, PartialEq)]
struct Remember {
    tool: bool,
    rules: Vec<Rule>,
    site: Option<String>,
    folders: Vec<PathBuf>,
}

impl Remember {
    /// What "always" would remember for a call, or `None` when it is not offered.
    fn offer(req: &Request) -> Option<Remember> {
        if req.unknown {
            return None;
        }
        let mut r = Remember::default();
        match &req.tool {
            Some(Approval::Tool) => r.tool = true,
            Some(Approval::Commands(commands)) => {
                r.rules = commands
                    .iter()
                    .map(|cmd| command::rule(cmd))
                    .collect::<Option<_>>()?
            }
            Some(Approval::Site(site)) => r.site = Some(site.clone()),
            Some(Approval::Once) => return None,
            None => {}
        }
        for path in &req.outside {
            let folder = folders::boundary(path)?;
            if !r.folders.contains(&folder) {
                r.folders.push(folder);
            }
        }
        Some(r)
    }

    /// The same as rules kept for the project.
    fn rules(&self, tool: &str) -> Vec<crate::permissions::Rule> {
        use crate::permissions::Rule as R;
        let mut out = Vec::new();
        if self.tool {
            out.push(R::Tool(tool.to_string()));
        }
        out.extend(self.rules.iter().cloned().map(R::Command));
        out.extend(self.site.iter().cloned().map(R::Site));
        out.extend(self.folders.iter().cloned().map(R::Folder));
        out
    }

    /// What "never" would refuse from now on: the tool, the command's first words or the site, when the call comes
    /// to one of them alone. A call of several commands offers none, since refusing all of them for one is more than
    /// was asked.
    fn refusal(tool: &str, req: &Request) -> Option<crate::permissions::Rule> {
        use crate::permissions::Rule as R;
        if req.unknown || !req.outside.is_empty() {
            return None;
        }
        match &req.tool {
            Some(Approval::Tool) => Some(R::Tool(tool.to_string())),
            Some(Approval::Commands(commands)) if commands.len() == 1 => {
                command::rule(&commands[0]).map(R::Command)
            }
            Some(Approval::Site(site)) => Some(R::Site(site.clone())),
            _ => None,
        }
    }

    /// The option's label, naming the rules and folders so the user sees what they allow.
    fn option_name(&self) -> String {
        let mut name = "Always allow".to_string();
        if !self.rules.is_empty() {
            let rules: Vec<String> = self.rules.iter().map(|r| format!("`{r}`")).collect();
            name = format!("{name} {}", rules.join(", "));
        }
        if let Some(site) = &self.site {
            name = format!("{name} {site}");
        }
        if !self.folders.is_empty() {
            let folders: Vec<String> = self.folders.iter().map(|f| folders::display(f)).collect();
            let join = if self.tool || !self.rules.is_empty() || self.site.is_some() {
                "; also files in"
            } else {
                " files in"
            };
            name = format!("{name}{join} {}", folders.join(", "));
        }
        name
    }
}

impl State {
    /// Whether earlier "always" answers, or rules kept beyond the session, cover this call.
    fn allows(&self, tool: &str, req: &Request, rules: &crate::permissions::Rules) -> bool {
        let tool_allowed = match &req.tool {
            None => true,
            Some(Approval::Tool) => self.always_allow.contains(tool) || rules.allows_tool(tool),
            Some(Approval::Commands(commands)) => {
                !commands.is_empty()
                    && commands.iter().all(|cmd| {
                        self.allowed_commands.iter().any(|r| r.covers(cmd))
                            || rules.allows_command(cmd)
                    })
            }
            Some(Approval::Site(site)) => {
                self.allowed_sites.contains(site) || rules.allows_site(site)
            }
            Some(Approval::Once) => false,
        };
        tool_allowed
            && !req.unknown
            && req.outside.iter().all(|p| {
                self.allowed_folders.iter().any(|f| p.starts_with(f)) || rules.allows_folder(p)
            })
    }

    fn remember(&mut self, tool: &str, what: Remember) {
        if what.tool {
            self.always_allow.insert(tool.to_string());
        }
        for r in what.rules {
            if !self.allowed_commands.contains(&r) {
                self.allowed_commands.push(r);
            }
        }
        if let Some(site) = what.site {
            if !self.allowed_sites.contains(&site) {
                self.allowed_sites.push(site);
            }
        }
        for f in what.folders {
            if !self.allowed_folders.contains(&f) {
                self.allowed_folders.push(f);
            }
        }
    }
}

/// How one of the session's MCP servers came up, for a client to show (`_meta.codezal.mcpServers`).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct McpServerState {
    pub name: String,
    /// `connected` or `failed`.
    pub state: &'static str,
    /// The tools of it the model was given.
    pub tools: usize,
    /// Why it failed, or what went wrong once it was connected (listing its tools).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A prompt an MCP server offers, as the command that asks for it.
pub struct McpPrompt {
    /// `mcp:<server>:<prompt>`, with anything but letters, digits, `-` and `_` made `_`, so it is one word.
    pub command: String,
    pub conn: Arc<codezal_tools::mcp::Connection>,
    pub def: codezal_tools::mcp::McpPromptDef,
}

impl McpPrompt {
    pub fn new(
        conn: Arc<codezal_tools::mcp::Connection>,
        def: codezal_tools::mcp::McpPromptDef,
    ) -> McpPrompt {
        let word = |s: &str| -> String {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        };
        McpPrompt {
            command: format!("mcp:{}:{}", word(&conn.name), word(&def.name)),
            conn,
            def,
        }
    }

    /// The prompt's arguments from what follows the command; see [`prompt_arguments`].
    pub fn arguments(&self, text: &str) -> Result<serde_json::Map<String, Value>, String> {
        prompt_arguments(&self.command, &self.def, text)
    }

    /// The arguments as a hint: `<required> [optional]`, or "no arguments".
    pub fn usage(&self) -> String {
        prompt_usage(&self.def)
    }
}

/// A prompt's arguments from the text after `/command`: `name=value` words fill arguments by name, and the rest of
/// the text fills the others in order, the last of them taking all that is left. A required argument left without
/// a value is an error that names it.
fn prompt_arguments(
    command: &str,
    def: &codezal_tools::mcp::McpPromptDef,
    text: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut out = serde_json::Map::new();
    let mut rest: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        match word.split_once('=') {
            Some((k, v)) if def.arguments.iter().any(|a| a.name == k) => {
                out.insert(k.to_string(), Value::String(v.to_string()));
            }
            _ => rest.push(word),
        }
    }
    let open: Vec<&codezal_tools::mcp::McpPromptArg> = def
        .arguments
        .iter()
        .filter(|a| !out.contains_key(&a.name))
        .collect();
    for (i, a) in open.iter().enumerate() {
        if rest.is_empty() {
            break;
        }
        let value = if i + 1 == open.len() {
            std::mem::take(&mut rest).join(" ")
        } else {
            rest.remove(0).to_string()
        };
        out.insert(a.name.clone(), Value::String(value));
    }
    if !rest.is_empty() {
        return Err(format!(
            "/{command} takes {}; `{}` is left over",
            prompt_usage(def),
            rest.join(" ")
        ));
    }
    let missing: Vec<&str> = def
        .arguments
        .iter()
        .filter(|a| a.required && !out.contains_key(&a.name))
        .map(|a| a.name.as_str())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "/{command} needs {}: {}",
            missing.join(", "),
            prompt_usage(def)
        ));
    }
    Ok(out)
}

fn prompt_usage(def: &codezal_tools::mcp::McpPromptDef) -> String {
    if def.arguments.is_empty() {
        return "no arguments".into();
    }
    def.arguments
        .iter()
        .map(|a| {
            if a.required {
                format!("<{}>", a.name)
            } else {
                format!("[{}]", a.name)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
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
}

/// The turns from a message on, as the snapshots each began and ended with, for going back to put back only what
/// changed during them. A turn whose end is not known (it failed to be taken, or snapshots were turned off later)
/// runs to the next message's snapshot, the last one to now.
fn turn_spans(
    items: &[Item],
    ends: &HashMap<String, String>,
    snapshots_off: bool,
) -> crate::snapshot::Scope {
    let starts: Vec<&String> = items
        .iter()
        .filter_map(|item| match item {
            Item::User {
                checkpoint: Some(c),
                ..
            } => Some(c),
            _ => None,
        })
        .collect();
    let spans = starts
        .iter()
        .enumerate()
        .map(|(n, start)| {
            let last = n + 1 == starts.len();
            // With snapshots off, messages after the last one with a snapshot have none: their turns run to now.
            let end = if last && snapshots_off {
                None
            } else {
                ends.get(*start)
                    .or_else(|| starts.get(n + 1).copied())
                    .cloned()
            };
            ((*start).clone(), end)
        })
        .collect();
    crate::snapshot::Scope::Turns(spans)
}

pub const REJECTED_RESULT: &str = "The user declined to run this tool call.";
/// What a call refused by a kept rule gets, followed by the rule.
/// The start of a call's result when a `beforeTool` hook refused it; what the hook said follows.
pub const REFUSED_BY_HOOK: &str = "A hook refused this call:";
/// How often `afterTurn` hooks may send the model back to work in one turn, so two that disagree cannot keep it
/// going for ever.
const HOOK_CONTINUES: u32 = 3;
pub const REFUSED_BY_RULE: &str =
    "The user's permission rules refuse this call; do not try to get around them. The rule:";
pub const CANCELLED_RESULT: &str = "The tool call was cancelled by the user before it ran.";
pub const SUPERSEDED_TEXT: &str = "superseded by a new user message";

/// How many calls that only read run at once; more wait for one of them to finish.
const MAX_ALONGSIDE: usize = 8;

/// A call that has been allowed and runs once awaited.
struct Ready {
    tool: Arc<dyn Tool>,
    args: Value,
    ctx: ToolContext,
}

/// Runs a call that [`Session::prepare`] allowed, or gives back why it does not run; true when it ran. A turn
/// stopped while the call waited for others to be allowed does not start it.
async fn run_ready(ready: Result<Ready, Box<ToolOutput>>) -> (ToolOutput, bool) {
    match ready {
        Ok(r) if r.ctx.cancel.is_cancelled() => (ToolOutput::error(CANCELLED_RESULT), false),
        Ok(r) => (r.tool.run(r.args, &r.ctx).await, true),
        Err(out) => (*out, false),
    }
}
/// Said to a subagent before its last model call.
const LAST_STEP: &str = "You have reached the last of the model calls you get for this task. Tools are off: do not \
call any, since a call now is not run and ends your work without an answer. Answer in text only, with what you \
found or did so far and what is left undone, so the agent that gave you the task can carry on from it.";
/// What the model is told when background commands ended, one line each.
fn ended_note(lines: &[String]) -> String {
    format!(
        "[Background commands ended: {}. Read what they wrote last with bash_output.]",
        lines.join("; ")
    )
}

/// The result of a tool a subagent called on its last model call, which does not run.
const STEP_LIMIT_RESULT: &str = "not run: the subagent had used all its model calls";

/// The room the summary request's transcript gets at each attempt, in percent of the first: a request refused
/// as too long is sent again a little shorter each time, so that as much detail as fits survives.
const SUMMARY_ROOM_PERCENT: [usize; 4] = [100, 70, 50, 35];
/// Longest summary asked for; notes much longer than this would take back the room compaction freed.
const SUMMARY_MAX_TOKENS: u32 = 16_384;

/// Why a compaction runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Why<'a> {
    /// Checked before every model call; runs only when the context is full enough.
    Full,
    /// The provider refused a request as too long.
    TooLong,
    /// The user asked, with what the summary should concentrate on.
    Asked { focus: Option<&'a str> },
}

/// What a compaction did.
#[derive(Debug, PartialEq)]
pub(crate) enum Compacted {
    /// The history was replaced by a summary; estimated tokens before and after.
    Done {
        before: usize,
        after: usize,
    },
    /// The context is not full enough to compact on its own.
    NotNeeded,
    /// There is no place to cut, for example a history of one message.
    NothingToCut,
    Failed(String),
}

impl Compacted {
    fn done(&self) -> bool {
        matches!(self, Compacted::Done { .. })
    }
}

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
            state: Mutex::new(State {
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
                spent: 0.0,
                nested_instructions: HashSet::new(),
                redo: None,
                thinking: None,
            }),
            registry: StdMutex::new(base_tools()),
            turn: StdMutex::new(None),
            mcp: Mutex::new(Vec::new()),
            mcp_prompts: StdMutex::new(Vec::new()),
            mcp_servers: StdMutex::new(Vec::new()),
            parent: None,
            agent: None,
            instructions: None,
            children: Mutex::new(HashMap::new()),
            child_usage: StdMutex::new(Vec::new()),
            subagent_stops: StdMutex::new(HashMap::new()),
            permission_lock: Arc::new(Mutex::new(())),
            snapshots: OnceLock::new(),
            snapshots_off: AtomicBool::new(false),
            jobs: Default::default(),
        }
    }

    /// The system prompt for this session's next model call.
    pub(crate) fn system_prompt(&self, eng: &Engine, planning: bool) -> String {
        let base = crate::prompt::system_prompt(&self.cwd, eng.home());
        let mut p = match &self.agent {
            Some(a) => a.system_prompt(&base),
            None => base,
        };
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

    pub fn cancel(&self) {
        if let Ok(t) = self.turn.lock() {
            if let Some(t) = t.as_ref() {
                t.cancel.cancel();
            }
        }
    }

    /// The store of file snapshots for this session's folder; `None` outside a repository, and for a subagent,
    /// which works inside its parent's turn and is gone back over with it.
    fn snapshots(&self, eng: &Engine) -> Option<&Snapshots> {
        if self.parent.is_some() {
            return None;
        }
        self.snapshots
            .get_or_init(|| Snapshots::for_folder(eng.home(), &self.cwd))
            .as_ref()
    }

    /// A snapshot of the files for the message about to be added, or `None` when none can be taken. One that
    /// fails or takes too long turns snapshots off for the rest of the session, so that later messages do not
    /// wait for it again.
    async fn checkpoint(&self, eng: &Engine) -> Option<String> {
        if self.snapshots_off.load(Ordering::Relaxed) {
            return None;
        }
        let s = self.snapshots(eng)?;
        let why = match s.capture(&self.id, None, "start").await {
            Ok(tree) => return Some(tree),
            Err(CaptureError::Busy) => {
                tracing::warn!(
                    "session {}: no snapshot of the files for this message: the store stayed busy",
                    self.id
                );
                return None;
            }
            Err(CaptureError::Failed(e)) => e,
        };
        tracing::warn!(
            "session {}: no snapshot of the files ({why}); going back will restore the conversation only",
            self.id
        );
        self.snapshots_off.store(true, Ordering::Relaxed);
        None
    }

    /// A snapshot of the files as the turn that began with snapshot `start` ends, so that going back puts back
    /// only what changed during turns, not what the user or another session changed between them. Once a day it
    /// also drops the snapshots too old to be kept, after the turn has answered.
    async fn turn_ended(&self, eng: &Engine, start: &str) {
        if self.snapshots_off.load(Ordering::Relaxed) {
            return;
        }
        let Some(s) = self.snapshots(eng) else {
            return;
        };
        let why = match s.capture(&self.id, Some(start), "end").await {
            Ok(_) => {
                let s = s.clone();
                tokio::spawn(async move {
                    if let Err(e) = s.prune_if_due().await {
                        tracing::warn!("cannot prune old file snapshots: {e}");
                    }
                });
                return;
            }
            // The turn then runs to the next message's snapshot when going back.
            Err(CaptureError::Busy) => return,
            Err(CaptureError::Failed(e)) => e,
        };
        tracing::warn!(
            "session {}: no snapshot of the files at the end of the turn ({why}); going back to its message \
             will put back what changed until then",
            self.id
        );
        self.snapshots_off.store(true, Ordering::Relaxed);
    }

    /// The files each turn among `items` changed by any means, commands included, by the snapshot its message
    /// began with, as paths relative to the working folder (absolute for those outside it). Empty where no
    /// snapshots are taken; a store that fails or stays busy leaves the lists to the tools' own paths.
    async fn turn_changes(&self, eng: &Engine, items: &[Item]) -> HashMap<String, Vec<String>> {
        if self.snapshots_off.load(Ordering::Relaxed) {
            return HashMap::new();
        }
        let Some(s) = self.snapshots(eng) else {
            return HashMap::new();
        };
        let starts: Vec<&str> = items
            .iter()
            .filter_map(|i| match i {
                Item::User {
                    checkpoint: Some(c),
                    ..
                }
                | Item::Summary {
                    turn_checkpoint: Some(c),
                    ..
                } => Some(c.as_str()),
                _ => None,
            })
            .collect();
        if starts.is_empty() {
            return HashMap::new();
        }
        let found = tokio::time::timeout(
            crate::snapshot::CAPTURE_TIMEOUT,
            s.turn_changes(&self.id, &starts),
        )
        .await;
        let changes = match found {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                tracing::warn!(
                    "session {}: cannot list the files turns changed: {e}",
                    self.id
                );
                return HashMap::new();
            }
            Err(_) => {
                tracing::warn!(
                    "session {}: listing the files turns changed took too long",
                    self.id
                );
                return HashMap::new();
            }
        };
        let cwd = folders::real(&self.cwd);
        changes
            .into_iter()
            .map(|(start, paths)| {
                let paths = paths
                    .into_iter()
                    .map(|p| {
                        let full = s.work_tree().join(&p);
                        full.strip_prefix(&cwd)
                            .unwrap_or(&full)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect();
                (start, paths)
            })
            .collect()
    }

    /// The user's messages in the history, oldest first, as places to go back to.
    pub async fn checkpoints(&self) -> Vec<Checkpoint> {
        let st = self.state.lock().await;
        st.items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match item {
                Item::User {
                    content,
                    checkpoint,
                } => Some(Checkpoint {
                    index,
                    text: codezal_providers::history::parts_text(content),
                    files: checkpoint.is_some(),
                }),
                _ => None,
            })
            .collect()
    }

    /// Goes back to the user's message at `index`: the history is cut before it and, with `files`, the files are
    /// put back as they were before it. Until the next message, [`Session::redo`] undoes this.
    pub async fn rewind(
        &self,
        eng: &Engine,
        index: usize,
        files: bool,
    ) -> Result<Rewound, RpcError> {
        // Held as a turn, so that no message is added while the history changes.
        let _reserved = self
            .begin_turn()
            .map_err(|_| RpcError::invalid_request("stop the running turn before going back"))?;
        let _end = EndTurn(self);
        let mut st = self.state.lock().await;
        let Some(Item::User {
            content,
            checkpoint,
        }) = st.items.get(index)
        else {
            return Err(RpcError::invalid_params(
                "there is no message of yours at that place in the history",
            ));
        };
        let text = codezal_providers::history::parts_text(content);
        let checkpoint = checkpoint.clone();
        let restored = if files {
            let tree = checkpoint.ok_or_else(|| {
                RpcError::invalid_params("no snapshot of the files was taken before that message")
            })?;
            let s = self
                .snapshots(eng)
                .ok_or_else(|| RpcError::invalid_params("this folder keeps no file snapshots"))?;
            let ends = s.turn_ends(&self.id).await.map_err(RpcError::internal)?;
            let scope = turn_spans(
                &st.items[index..],
                &ends,
                self.snapshots_off.load(Ordering::Relaxed),
            );
            Some(
                s.restore(&self.id, &tree, &scope)
                    .await
                    .map_err(RpcError::internal)?,
            )
        } else {
            None
        };
        let before = std::mem::take(&mut st.items);
        st.items = before[..index].to_vec();
        st.redo = Some(Redo {
            items: before,
            files: restored
                .as_ref()
                .map(|r| (r.before.clone(), r.paths.clone())),
        });
        self.history_replaced(eng, &mut st);
        Ok(Rewound {
            text,
            paths: restored.map(|r| r.paths).unwrap_or_default(),
        })
    }

    /// Starts a branch: a new session whose history is this one's before the user's message at `index`, with
    /// this one left as it is. No file is changed. The copied messages lose their file snapshots: those were
    /// taken under this session's name, and going back to them in the branch could put back files the branch
    /// never had. A subagent session has no branches, since it belongs to its parent's conversation.
    pub async fn fork(&self, eng: &Engine, index: usize) -> Result<Forked, RpcError> {
        if self.parent.is_some() {
            return Err(RpcError::invalid_request(
                "a subagent's session cannot be branched",
            ));
        }
        // Held as a turn, so that the history copied is not one a turn is half way through.
        let _reserved = self
            .begin_turn()
            .map_err(|_| RpcError::invalid_request("stop the running turn before branching"))?;
        let _end = EndTurn(self);
        let st = self.state.lock().await;
        let Some(Item::User { content, .. }) = st.items.get(index) else {
            return Err(RpcError::invalid_params(
                "there is no message of yours at that place in the history",
            ));
        };
        let text = codezal_providers::history::parts_text(content);
        let items: Vec<Item> = st.items[..index]
            .iter()
            .cloned()
            .map(|item| match item {
                Item::User { content, .. } => Item::User {
                    content,
                    checkpoint: None,
                },
                other => other,
            })
            .collect();
        let id = uuid::Uuid::new_v4().to_string();
        eng.store
            .branch(&self.id, &id, &items)
            .map_err(|e| RpcError::internal(format!("cannot write the branch: {e:#}")))?;
        Ok(Forked { id, text })
    }

    /// Undoes the last rewind, history and files, if no message was sent since. Returns the files it changed.
    pub async fn redo(&self, eng: &Engine) -> Result<Vec<String>, RpcError> {
        let _reserved = self
            .begin_turn()
            .map_err(|_| RpcError::invalid_request("stop the running turn first"))?;
        let _end = EndTurn(self);
        let mut st = self.state.lock().await;
        let Some(redo) = st.redo.take() else {
            return Err(RpcError::invalid_request("there is nothing to redo"));
        };
        let mut paths = Vec::new();
        if let Some((tree, changed)) = &redo.files {
            let scope = crate::snapshot::Scope::Paths(changed.clone());
            let restored = match self.snapshots(eng) {
                Some(s) => s.restore(&self.id, tree, &scope).await,
                None => Err("this folder keeps no file snapshots".into()),
            };
            match restored {
                Ok(r) => paths = r.paths,
                Err(e) => {
                    st.redo = Some(redo);
                    return Err(RpcError::internal(e));
                }
            }
        }
        st.items = redo.items;
        self.history_replaced(eng, &mut st);
        Ok(paths)
    }

    /// After the history was replaced: the session file is written anew, and nothing measured of the old
    /// history counts any more.
    fn history_replaced(&self, eng: &Engine, st: &mut State) {
        st.context_tokens = 0;
        st.context_len = 0;
        st.compacted = false;
        if let Err(e) = eng.store.rewrite(&self.id, &st.items) {
            tracing::error!("session {}: cannot write history: {e:#}", self.id);
        }
    }

    /// Queues a steering message for the running turn and waits until it is in the history.
    pub async fn steer(&self, eng: &Engine, blocks: Vec<ContentBlock>) -> Result<(), RpcError> {
        let mut parts = crate::pictures::prompt_parts(&blocks, eng.config.image_input)?;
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

    /// Adds what a model call cost to the session's total and the session file, when the model's price is known.
    pub(crate) async fn charge(
        &self,
        eng: &Engine,
        provider: Option<&str>,
        model: &str,
        t: Tokens,
    ) {
        if let Some(cost) = eng.prices.cost(provider, model, t) {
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
        let overhead = eng
            .resolve(model.as_deref())
            .map(|(p, _)| self.overhead(eng, p.as_ref()))
            .unwrap_or(0);
        let used = context_estimate(&*self.state.lock().await, overhead);
        SessionUpdate::UsageUpdate {
            used,
            size: eng.context_window(model.as_deref()),
            cost: self.cost().await,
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
        *t = Some(TurnCtl {
            cancel: cancel.clone(),
            steer: tx,
            read_only: false,
        });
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
        let result = match crate::pictures::prompt_parts(&blocks, eng.config.image_input) {
            Err(e) => Err(e),
            Ok(parts) if self.compact_command(&parts).is_some() => {
                let focus = self.compact_command(&parts).flatten();
                self.compact_on_request(eng, client, &cancel, focus.as_deref())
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
        drop(turn);
        // Steering that arrived after the last check gets an error through its dropped ack.
        rx.close();
        while rx.try_recv().is_ok() {}
        result
    }

    /// Runs the `beforePrompt` hooks on a message from the person: one may refuse it, and what the others write is
    /// added to it. A subagent's task comes from a model and is left alone.
    async fn before_prompt(
        &self,
        eng: &Engine,
        parts: &mut Vec<Part>,
        cancel: &CancellationToken,
    ) -> Result<(), RpcError> {
        if self.parent.is_some() {
            return Ok(());
        }
        let hooks = crate::hooks::for_folder(&eng.config, &self.cwd);
        if hooks.before_prompt.is_empty() {
            return Ok(());
        }
        let prompt: Vec<&str> = parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text } => Some(text.as_str()),
                Part::Image { .. } => None,
            })
            .collect();
        let said = crate::hooks::run(
            &hooks.before_prompt,
            crate::hooks::Event::BeforePrompt,
            None,
            json!({ "prompt": prompt.join("\n") }),
            &self.hook_place(eng),
            cancel,
        )
        .await;
        if let Some(why) = said.blocked {
            return Err(RpcError::invalid_params(format!(
                "A hook refused this prompt: {why}"
            )));
        }
        for text in said.output {
            parts.push(Part::Text {
                text: format!("[Added by a beforePrompt hook]\n{text}"),
            });
        }
        Ok(())
    }

    fn hook_place<'a>(&'a self, eng: &'a Engine) -> crate::hooks::Place<'a> {
        crate::hooks::Place {
            cwd: &self.cwd,
            env: &eng.env,
            reaper: eng.reaper.as_deref(),
            session_id: &self.id,
        }
    }

    /// Runs the `afterTurn` hooks once the model has ended its turn with `answer`; what one that exits with status
    /// 2 wrote, which the model is given to go on with.
    async fn after_turn(
        &self,
        eng: &Engine,
        answer: &str,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let hooks = crate::hooks::for_folder(&eng.config, &self.cwd);
        if hooks.after_turn.is_empty() {
            return None;
        }
        crate::hooks::run(
            &hooks.after_turn,
            crate::hooks::Event::AfterTurn,
            None,
            json!({ "answer": crate::hooks::clipped(answer, crate::hooks::RESULT_CHARS) }),
            &self.hook_place(eng),
            cancel,
        )
        .await
        .blocked
    }

    /// Runs the `afterTool` hooks on a call that ran; one that exits with status 2 adds what it wrote to the
    /// result, for the model to act on.
    async fn after_tool(
        &self,
        eng: &Engine,
        c: &ToolCallItem,
        mut out: ToolOutput,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let hooks = crate::hooks::for_folder(&eng.config, &self.cwd);
        if hooks.after_tool.is_empty() || cancel.is_cancelled() {
            return out;
        }
        let data = json!({
            "tool": c.name,
            "input": parse_args(&c.arguments).unwrap_or(Value::Null),
            "output": crate::hooks::clipped(&out.text, crate::hooks::RESULT_CHARS),
            "isError": out.is_error,
        });
        let said = crate::hooks::run(
            &hooks.after_tool,
            crate::hooks::Event::AfterTool,
            Some(&c.name),
            data,
            &self.hook_place(eng),
            cancel,
        )
        .await;
        if let Some(why) = said.blocked {
            out.text = format!("{}\n\n[A hook said about this call]\n{why}", out.text);
        }
        out
    }

    /// The focus of a `/compact [focus]` message, `Some(None)` for a bare `/compact`; `None` for any other
    /// message. A subagent's task is never taken as the command: it comes from a model, not from the user.
    fn compact_command(&self, parts: &[Part]) -> Option<Option<String>> {
        if self.parent.is_some() || parts.len() != 1 {
            return None;
        }
        let Some(Part::Text { text }) = parts.first() else {
            return None;
        };
        let rest = text.trim().strip_prefix("/compact")?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let focus = rest.trim();
        Some((!focus.is_empty()).then(|| focus.to_string()))
    }

    /// Compacts because the user asked, and answers with what it did. Nothing goes into the history, so the
    /// request does not take the room it frees.
    async fn compact_on_request(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        cancel: &CancellationToken,
        focus: Option<&str>,
    ) -> Result<PromptResponse, RpcError> {
        let model_override = self.state.lock().await.model.clone();
        let (provider, model) = eng.resolve(model_override.as_deref())?;
        let outcome = self
            .compact(eng, client, &provider, &model, cancel, Why::Asked { focus })
            .await;
        if cancel.is_cancelled() {
            return Ok(PromptResponse {
                stop_reason: StopReason::Cancelled,
                usage: None,
            });
        }
        let text = match outcome {
            Compacted::Done { before, after } => {
                format!("Conversation compacted: about {before} → {after} tokens.")
            }
            Compacted::NotNeeded | Compacted::NothingToCut => {
                "There is nothing to compact yet.".to_string()
            }
            Compacted::Failed(e) => format!("Compaction failed: {e}"),
        };
        self.notify(
            client,
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text(text),
                message_id: None,
            },
        );
        Ok(PromptResponse {
            stop_reason: StopReason::EndTurn,
            usage: None,
        })
    }

    /// Replaces a `/mcp:<server>:<prompt> [arguments]` message with the messages the server writes for it.
    async fn expand_mcp_prompt(
        &self,
        parts: &mut [Part],
        cancel: &CancellationToken,
    ) -> Result<(), RpcError> {
        // A subagent's task comes from a model, not from the person, and is taken as it is written.
        if self.parent.is_some() {
            return Ok(());
        }
        let Some(Part::Text { text }) = parts.first_mut() else {
            return Ok(());
        };
        let Some(line) = text.trim_start().strip_prefix("/mcp:") else {
            return Ok(());
        };
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let command = format!("mcp:{word}");
        let found = self.mcp_prompts.lock().ok().and_then(|all| {
            all.iter()
                .find(|p| p.command == command)
                .map(|p| (p.conn.clone(), p.def.clone(), p.arguments(rest)))
        });
        let Some((conn, def, arguments)) = found else {
            return Err(RpcError::invalid_params(format!(
                "no MCP server of this session offers /{command}"
            )));
        };
        let arguments = arguments.map_err(RpcError::invalid_params)?;
        let got = tokio::select! {
            r = conn.get_prompt(&def.name, &arguments) => r,
            _ = cancel.cancelled() => return Err(RpcError::invalid_request("cancelled")),
        };
        match got {
            Ok(expanded) if expanded.trim().is_empty() => Err(RpcError::invalid_params(format!(
                "/{command} gave an empty prompt"
            ))),
            Ok(expanded) => {
                *text = expanded;
                Ok(())
            }
            Err(e) => Err(RpcError::invalid_params(format!(
                "/{command} failed: {e:#}"
            ))),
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
            },
        );
        Ok(())
    }

    async fn set_title_from(&self, eng: &Engine, client: &Arc<dyn Client>, parts: &[Part]) {
        let mut st = self.state.lock().await;
        if st.title.is_some() {
            return;
        }
        let Some(title) = title_from(parts) else {
            return;
        };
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
                title: Some(title),
                updated_at: Some(chrono::Utc::now().to_rfc3339()),
            },
        );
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
        self.set_title_from(eng, client, &parts).await;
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
            // Background commands that ended since the model last heard: it may be waiting on one. A subagent's
            // end too, as they are shared; the session the person talks to is told, not a subagent at work.
            if self.parent.is_none() {
                let ended = self.jobs.take_ended();
                if !ended.is_empty() {
                    self.push(eng, vec![Item::user_text(ended_note(&ended))])
                        .await;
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
            let req = ModelRequest {
                model: model.clone(),
                system: self.system_prompt(eng, planning),
                items: self.state.lock().await.items.clone(),
                tools: offered(&registry, provider.as_ref(), eng.config.web_search),
                max_tokens: eng.config.max_output_tokens,
                cache_key: Some(self.id.clone()),
                effort,
            };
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
                            self.notify(client, SessionUpdate::AgentMessageChunk { content: ContentBlock::text(t), message_id: None });
                        }
                        Some(Ok(ModelEvent::ReasoningDelta(t))) => {
                            self.notify(client, SessionUpdate::AgentThoughtChunk { content: ContentBlock::text(t), message_id: None });
                        }
                        Some(Ok(ModelEvent::Reasoning { text, signature, redacted })) => {
                            flush(&mut body, &mut segment);
                            body.push(Item::Reasoning { text, signature, redacted });
                        }
                        Some(Ok(ModelEvent::ToolCall { call_id, name, arguments })) => {
                            flush(&mut body, &mut segment);
                            body.push(Item::ToolCall { call_id: call_id.clone(), name: name.clone(), arguments: arguments.clone() });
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
                            let tokens = Tokens { input: input_tokens, output: output_tokens, cache_read: cache_read_tokens, cache_write: cache_write_tokens };
                            self.charge(eng, provider_id.as_deref(), &model, tokens).await;
                            self.notify(client, SessionUpdate::UsageUpdate { used: input_tokens + output_tokens, size: eng.context_window(model_override.as_deref()), cost: self.cost().await });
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
                                    vec![Item::user_text(format!(
                                        "[A hook did not let the turn end yet. It said:]\n{why}"
                                    ))],
                                )
                                .await;
                                continue;
                            }
                        }
                        return Ok(done(reason, &usage));
                    }
                }
            }

            let results = self.run_tools(eng, client, &registry, &calls, cancel).await;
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

    fn announce_call(
        &self,
        client: &Arc<dyn Client>,
        registry: &Registry,
        call_id: &str,
        name: &str,
        arguments: &str,
    ) {
        let args = parse_args(arguments).unwrap_or_default();
        let tool = registry.get(name);
        self.notify(
            client,
            SessionUpdate::ToolCall(ToolCall {
                tool_call_id: call_id.into(),
                title: tool
                    .as_ref()
                    .map(|t| t.title(&args))
                    .unwrap_or_else(|| name.into()),
                kind: tool.as_ref().map(|t| t.kind()),
                status: Some(ToolCallStatus::Pending),
                content: vec![],
                locations: tool
                    .as_ref()
                    .map(|t| t.locations(&args, &self.cwd))
                    .unwrap_or_default(),
                meta: crate::subagent::call_meta(name, None)
                    .or_else(|| crate::convert::looking_meta(tool.as_deref(), &args)),
                raw_input: Some(args),
                raw_output: None,
            }),
        );
    }

    /// Tells the client that announced calls will not run. They are not in the history, so they need no result.
    fn drop_calls(&self, client: &Arc<dyn Client>, calls: &[ToolCallItem], why: &str) {
        for c in calls {
            self.notify(
                client,
                SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                    tool_call_id: c.call_id.clone(),
                    status: Some(ToolCallStatus::Failed),
                    content: Some(vec![ToolCallContent::Content {
                        content: ContentBlock::text(why),
                    }]),
                    ..Default::default()
                }),
            );
        }
    }

    fn finish_call(&self, client: &Arc<dyn Client>, call_id: &str, out: &ToolOutput) {
        let mut content = Vec::new();
        if let Some(d) = &out.diff {
            content.push(ToolCallContent::Diff {
                path: d.path.clone(),
                old_text: d.old_text.clone(),
                new_text: d.new_text.clone(),
            });
        }
        content.push(ToolCallContent::Content {
            content: ContentBlock::text(clip(&out.text)),
        });
        self.notify(
            client,
            SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                tool_call_id: call_id.into(),
                status: Some(if out.is_error {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Completed
                }),
                content: Some(content),
                locations: (!out.locations.is_empty()).then(|| out.locations.clone()),
                raw_output: Some(json!({ "output": clip(&out.text), "isError": out.is_error })),
                ..Default::default()
            }),
        );
        if let Some(entries) = &out.plan {
            self.notify(
                client,
                SessionUpdate::Plan {
                    entries: entries.clone(),
                },
            );
        }
    }

    /// Runs the calls and returns one result item per call, in order. Calls run one after another, except that
    /// subagent calls next to each other run together: that is how the model asks for independent tasks to be
    /// done at once, and each works in its own session. Calls next to each other that only read, search or fetch
    /// also run together (see [`Session::run_alongside`]).
    async fn run_tools(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        calls: &[ToolCallItem],
        cancel: &CancellationToken,
    ) -> Vec<Item> {
        let mut outs: Vec<ToolOutput> = Vec::with_capacity(calls.len());
        let mut i = 0;
        while i < calls.len() {
            let alongside = calls[i..]
                .iter()
                .take_while(|c| registry.get(&c.name).is_some_and(|t| t.parallel()))
                .count();
            if alongside > 1 {
                let group = &calls[i..i + alongside];
                outs.extend(
                    self.run_alongside(eng, client, registry, group, cancel)
                        .await,
                );
                i += alongside;
                continue;
            }
            let together = calls[i..]
                .iter()
                .take_while(|c| c.name == crate::subagent::NAME)
                .count()
                .max(1);
            let group = &calls[i..i + together];
            // Each subagent can be stopped alone, from before it starts: those beyond the first few wait.
            let stops: Vec<CancellationToken> = group
                .iter()
                .map(|c| {
                    if c.name != crate::subagent::NAME {
                        return cancel.clone();
                    }
                    let t = cancel.child_token();
                    if let Ok(mut all) = self.subagent_stops.lock() {
                        all.insert(c.call_id.clone(), t.clone());
                    }
                    t
                })
                .collect();
            if together == 1 {
                outs.push(
                    self.run_and_finish(eng, client, registry, &group[0], &stops[0])
                        .await,
                );
            } else {
                // Made into a list first: a stream that maps with a closure here trips the compiler's check
                // that the turn's future can move between threads.
                let mut runs = Vec::with_capacity(group.len());
                for (c, stop) in group.iter().zip(&stops) {
                    runs.push(self.run_and_finish(eng, client, registry, c, stop));
                }
                let done: Vec<ToolOutput> = futures::stream::iter(runs)
                    .buffered(crate::subagent::MAX_TOGETHER)
                    .collect()
                    .await;
                outs.extend(done);
            }
            if let Ok(mut all) = self.subagent_stops.lock() {
                for c in group {
                    all.remove(&c.call_id);
                }
            }
            i += together;
        }
        calls
            .iter()
            .zip(outs)
            .map(|(c, out)| Item::ToolResult {
                call_id: c.call_id.clone(),
                output: out.text,
                is_error: out.is_error,
                images: out.images,
            })
            .collect()
    }

    /// Stops the subagent that `call_id` runs, or keeps it from starting; false when no such call is running.
    pub fn stop_subagent(&self, call_id: &str) -> bool {
        let stop = self
            .subagent_stops
            .lock()
            .ok()
            .and_then(|all| all.get(call_id).cloned());
        stop.map(|t| t.cancel()).is_some()
    }

    /// Runs one call and tells the client its result.
    async fn run_and_finish(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        c: &ToolCallItem,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let out = if cancel.is_cancelled() {
            ToolOutput::error(CANCELLED_RESULT)
        } else {
            self.run_one(eng, client, registry, c, cancel).await
        };
        self.finish_call(client, &c.call_id, &out);
        out
    }

    /// Calls that only read run together, so that a model that reads many files at once waits for the slowest
    /// one rather than for their sum. Each is allowed first, one after another and before any of them runs, so
    /// that questions come one at a time as they do for a lone call; then those allowed run, at most
    /// [`MAX_ALONGSIDE`] at once, and each is finished in the order the model gave them.
    async fn run_alongside(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        group: &[ToolCallItem],
        cancel: &CancellationToken,
    ) -> Vec<ToolOutput> {
        let mut runs = Vec::with_capacity(group.len());
        for c in group {
            let ready = if cancel.is_cancelled() {
                Err(Box::new(ToolOutput::error(CANCELLED_RESULT)))
            } else {
                self.prepare(eng, client, registry, c, cancel).await
            };
            runs.push(run_ready(ready));
        }
        let mut done = futures::stream::iter(runs).buffered(MAX_ALONGSIDE);
        let mut outs = Vec::with_capacity(group.len());
        for c in group {
            let out = match done.next().await {
                Some((out, true)) => {
                    let out = self.after_tool(eng, c, out, cancel).await;
                    self.add_nested_instructions(c, out).await
                }
                Some((out, false)) => out,
                None => ToolOutput::error(CANCELLED_RESULT),
            };
            self.finish_call(client, &c.call_id, &out);
            outs.push(out);
        }
        outs
    }

    async fn run_one(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        c: &ToolCallItem,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        if c.name == crate::subagent::NAME && registry.get(&c.name).is_some() {
            return self.run_subagent(eng, client, c, cancel).await;
        }
        // Asking needs the client, which a tool does not get; the checks before it (rules, hooks) still apply.
        if c.name == crate::question::NAME && registry.get(&c.name).is_some() {
            let ready = match self.prepare(eng, client, registry, c, cancel).await {
                Ok(r) => r,
                Err(out) => return *out,
            };
            let out = self.run_question(client, c, &ready.args, cancel).await;
            return self.after_tool(eng, c, out, cancel).await;
        }
        let (out, ran) = run_ready(self.prepare(eng, client, registry, c, cancel).await).await;
        if !ran {
            return out;
        }
        let out = self.after_tool(eng, c, out, cancel).await;
        self.add_nested_instructions(c, out).await
    }

    /// Everything before a call runs: its arguments, the question in the asking modes, and the context it runs
    /// with. An error is the call's result, and the call does not run.
    async fn prepare(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        c: &ToolCallItem,
        cancel: &CancellationToken,
    ) -> Result<Ready, Box<ToolOutput>> {
        let Some(tool) = registry.get(&c.name) else {
            return Err(Box::new(ToolOutput::error(format!(
                "there is no tool named `{}`",
                c.name
            ))));
        };
        let args = match parse_args(&c.arguments) {
            Ok(a) => a,
            Err(e) => return Err(Box::new(ToolOutput::error(e))),
        };
        // Refusals kept beyond the session hold in every mode.
        let (rules, problems) = crate::permissions::load(&eng.config, &self.cwd);
        for p in &problems {
            tracing::warn!("{p}");
        }
        let undecided = {
            let approval = tool.approval(&args);
            let (paths, _) = self.reach(tool.as_ref(), &approval, &args);
            let call = crate::permissions::Call {
                tool: &c.name,
                commands: match &approval {
                    Approval::Commands(c) => Some(c.as_slice()),
                    _ => None,
                },
                site: match &approval {
                    Approval::Site(s) => Some(s.as_str()),
                    _ => None,
                },
                paths: &paths,
            };
            match rules.verdict(&call) {
                crate::permissions::Verdict::Refused(rule) => {
                    return Err(Box::new(ToolOutput::error(format!(
                        "{REFUSED_BY_RULE} `{rule}`."
                    ))))
                }
                crate::permissions::Verdict::Ask => true,
                crate::permissions::Verdict::Free => false,
            }
        };
        let mode = self.state.lock().await.mode.clone();
        let read_only = self.read_only_turn();
        if let Some(why) = refused_by_turn(&mode, read_only, tool.as_ref(), &c.name) {
            return Err(Box::new(ToolOutput::error(why)));
        }
        // A turn that may not change files asks as plan mode does, whatever the session's mode: a command that
        // only reads runs, any other is asked about.
        let mode = if read_only {
            MODE_PLAN.to_string()
        } else {
            mode
        };
        // Before the person is asked, so that a call a hook refuses is not put to them.
        let hooks = crate::hooks::for_folder(&eng.config, &self.cwd);
        if !hooks.before_tool.is_empty() {
            let said = crate::hooks::run(
                &hooks.before_tool,
                crate::hooks::Event::BeforeTool,
                Some(&c.name),
                json!({ "tool": c.name, "input": args }),
                &self.hook_place(eng),
                cancel,
            )
            .await;
            if let Some(why) = said.blocked {
                return Err(Box::new(ToolOutput::error(format!(
                    "{REFUSED_BY_HOOK} {why}"
                ))));
            }
        }
        // A deletion that may reach outside the working folder, and a call that reaches the saved API keys, are
        // asked about in every mode, each time.
        let reaches_out = folders::removal_reaches_out(&tool.removals(&args), &self.cwd) || {
            let (paths, _) = self.reach(tool.as_ref(), &tool.approval(&args), &args);
            folders::touches_keys(&paths, eng.home())
                || folders::command_touches_keys(&tool.command_words(&args), &self.cwd, eng.home())
        };
        let mut req = if mode == MODE_FULL_ACCESS {
            Request::default()
        } else {
            self.request(eng, tool.as_ref(), &args)
        };
        // In plan mode a command that only reads runs as a read does; any other is asked about as in `ask`.
        if mode == MODE_PLAN {
            if let Some(Approval::Commands(commands)) = &req.tool {
                if !commands.is_empty() && commands.iter().all(|c| command::read_only(c)) {
                    req.tool = None;
                }
            }
        }
        // A command that cannot be told apart while commands are refused is asked about, with nothing to remember.
        if undecided {
            req = self.request(eng, tool.as_ref(), &args);
        }
        let allowed = !reaches_out
            && !undecided
            && (mode == MODE_FULL_ACCESS || self.state.lock().await.allows(&c.name, &req, &rules));
        if !allowed {
            let offer = if reaches_out || undecided {
                None
            } else {
                Remember::offer(&req)
            };
            let refusal = if reaches_out || undecided {
                None
            } else {
                Remember::refusal(&c.name, &req)
            };
            let always = offer.as_ref().map(Remember::option_name);
            let never = refusal.as_ref().map(|r| format!("Never allow `{r}`"));
            match self
                .ask(
                    client,
                    tool.as_ref(),
                    c,
                    &args,
                    Kept { always, never },
                    cancel,
                )
                .await
            {
                Permission::Allow => {}
                Permission::AllowAlways => {
                    // A client may answer "always" where it was not offered; that is a single allow.
                    if let Some(offer) = offer {
                        let kept = offer.rules(&c.name);
                        self.state.lock().await.remember(&c.name, offer);
                        if let Err(e) =
                            crate::permissions::remember(eng.home(), &self.cwd, &kept, &[])
                        {
                            tracing::warn!("the answer is kept for this session only: {e:#}");
                        }
                    }
                }
                Permission::RejectAlways => {
                    if let Some(rule) = refusal {
                        if let Err(e) =
                            crate::permissions::remember(eng.home(), &self.cwd, &[], &[rule])
                        {
                            tracing::warn!("the refusal could not be kept: {e:#}");
                        }
                    }
                    return Err(Box::new(ToolOutput::error(REJECTED_RESULT)));
                }
                Permission::Reject => return Err(Box::new(ToolOutput::error(REJECTED_RESULT))),
                Permission::Cancelled => return Err(Box::new(ToolOutput::error(CANCELLED_RESULT))),
            }
        }
        self.notify(
            client,
            SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                tool_call_id: c.call_id.clone(),
                status: Some(ToolCallStatus::InProgress),
                ..Default::default()
            }),
        );
        // The model the turn asks, resolved as the turn resolved it.
        let model_override = self.state.lock().await.model.clone();
        let model = eng
            .resolve(model_override.as_deref())
            .ok()
            .map(|(provider, model)| SessionModel {
                provider,
                model,
                session: Some(self.id.clone()),
            });
        let ctx = ToolContext {
            cwd: self.cwd.clone(),
            cancel: cancel.child_token(),
            reaper: eng.reaper.clone(),
            env: eng.env.clone(),
            image_input: eng.config.image_input,
            jobs: self.jobs.clone(),
            model,
        };
        Ok(Ready { tool, args, ctx })
    }

    /// A file read brings the instructions of the folders between it and the working folder that the session
    /// has not seen yet. Done in the order the calls were given, so which read carries them does not depend on
    /// which finished first.
    async fn add_nested_instructions(&self, c: &ToolCallItem, mut out: ToolOutput) -> ToolOutput {
        if c.name == "read" && !out.is_error {
            if let Some(loc) = out.locations.first() {
                let mut st = self.state.lock().await;
                let extra = crate::prompt::nested_instructions(
                    &self.cwd,
                    Path::new(&loc.path),
                    &mut st.nested_instructions,
                );
                out.text.push_str(&extra);
            }
        }
        out
    }

    /// What this call needs allowed in the asking mode: the tool itself if it is asked about, and the places
    /// outside the working folder it reaches (the files a tool names, the paths in a command's arguments).
    fn request(&self, eng: &Engine, tool: &dyn Tool, args: &Value) -> Request {
        let inside = Folders::new(&self.cwd, eng.home());
        let approval = tool.approval(args);
        let (paths, unknown) = self.reach(tool, &approval, args);
        Request {
            tool: tool.needs_permission().then_some(approval),
            outside: paths.into_iter().filter(|p| !inside.contains(p)).collect(),
            unknown,
        }
    }

    /// The places a call names: the files a tool works on, or the paths in a command's arguments, with whether a
    /// command names one through a variable.
    fn reach(&self, tool: &dyn Tool, approval: &Approval, args: &Value) -> (Vec<PathBuf>, bool) {
        match approval {
            Approval::Commands(commands) => {
                let reach = folders::command_reach(commands, &self.cwd);
                (reach.paths, reach.unknown)
            }
            _ => (
                tool.locations(args, &self.cwd)
                    .iter()
                    .map(|l| folders::real(Path::new(&l.path)))
                    .collect(),
                false,
            ),
        }
    }

    async fn ask(
        &self,
        client: &Arc<dyn Client>,
        tool: &dyn Tool,
        c: &ToolCallItem,
        args: &Value,
        kept: Kept,
        cancel: &CancellationToken,
    ) -> Permission {
        let Kept { always, never } = kept;
        // The change an edit would make, so the question shows what is allowed.
        let content = tool.preview(args, &self.cwd).await.map(|d| {
            vec![ToolCallContent::Diff {
                path: d.path,
                old_text: d.old_text,
                new_text: d.new_text,
            }]
        });
        let req = RequestPermissionRequest {
            session_id: self.id.clone(),
            tool_call: ToolCallUpdate {
                tool_call_id: c.call_id.clone(),
                title: Some(tool.title(args)),
                kind: Some(tool.kind()),
                status: Some(ToolCallStatus::Pending),
                content,
                locations: Some(tool.locations(args, &self.cwd)).filter(|l| !l.is_empty()),
                raw_input: Some(args.clone()),
                ..Default::default()
            },
            options: [
                Some(PermissionOption {
                    option_id: "allow".into(),
                    name: "Allow".into(),
                    kind: "allow_once".into(),
                }),
                always.map(|name| PermissionOption {
                    option_id: "allow-always".into(),
                    name,
                    kind: "allow_always".into(),
                }),
                Some(PermissionOption {
                    option_id: "reject".into(),
                    name: "Reject".into(),
                    kind: "reject_once".into(),
                }),
                never.map(|name| PermissionOption {
                    option_id: "reject-always".into(),
                    name,
                    kind: "reject_always".into(),
                }),
            ]
            .into_iter()
            .flatten()
            .collect(),
        };
        let resp = tokio::select! {
            r = client.request_permission(req) => r,
            _ = cancel.cancelled() => return Permission::Cancelled,
        };
        match resp {
            Ok(r) => match r.outcome {
                PermissionOutcome::Selected { option_id } => match option_id.as_str() {
                    "allow" => Permission::Allow,
                    "allow-always" => Permission::AllowAlways,
                    "reject-always" => Permission::RejectAlways,
                    _ => Permission::Reject,
                },
                PermissionOutcome::Cancelled if cancel.is_cancelled() => Permission::Cancelled,
                PermissionOutcome::Cancelled => Permission::Reject,
            },
            Err(e) => {
                tracing::warn!("permission request failed: {e}");
                Permission::Reject
            }
        }
    }

    /// Summarises the older part of the history: on its own once the context passes the window minus the
    /// configured reserve, at once when the provider refused a request as too long or the user asked.
    async fn compact(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        provider: &Arc<dyn codezal_providers::Provider>,
        model: &str,
        cancel: &CancellationToken,
        why: Why<'_>,
    ) -> Compacted {
        let focus = match why {
            Why::Asked { focus } => focus,
            Why::Full | Why::TooLong => None,
        };
        // What every request carries besides the history. The check before each call needs it only where no call
        // has measured the context yet, and building the system prompt reads files, so it is not worked out for
        // nothing.
        let unmeasured = self.state.lock().await.context_tokens == 0;
        let model_override = self.state.lock().await.model.clone();
        let window = eng.context_window(model_override.as_deref());
        let overhead =
            (unmeasured || why != Why::Full).then(|| self.overhead(eng, provider.as_ref()));
        let (items, due) = {
            let st = self.state.lock().await;
            (
                st.items.clone(),
                compaction_due(&st, &eng.config.compaction, window, overhead.unwrap_or(0)),
            )
        };
        if why == Why::Full && !due {
            return Compacted::NotNeeded;
        }
        let overhead = overhead.unwrap_or_else(|| self.overhead(eng, provider.as_ref()));
        let keep = (window / 5).min(eng.config.compaction.keep_recent_tokens) as usize;
        let Some(split) = crate::compact::split_point(&items, keep)
            .filter(|&split| crate::compact::anything_to_summarise(&items[..split]))
        else {
            return Compacted::NothingToCut;
        };
        let before: usize = overhead + items.iter().map(crate::compact::estimate).sum::<usize>();
        let previous = crate::compact::previous_summary(&items[..split]);
        let request = crate::compact::request_in_progress(&items, split);
        // The transcript can itself be too long when the configured window is larger than the model's real one;
        // then it is sent again with less room, each time shortened further.
        let room = ((window as usize) * 6 / 10)
            .saturating_sub(previous.map_or(0, crate::compact::text_tokens));
        let mut attempt = 0;
        let notes = loop {
            let budget = room * SUMMARY_ROOM_PERCENT[attempt] / 100;
            attempt += 1;
            let transcript = crate::compact::transcript(&items[..split], budget);
            let req = ModelRequest {
                model: model.into(),
                system: crate::compact::SUMMARISER_SYSTEM.into(),
                items: vec![Item::user_text(crate::compact::summary_request(
                    previous,
                    &transcript,
                    focus,
                ))],
                tools: Vec::new(),
                max_tokens: eng.config.max_output_tokens.min(SUMMARY_MAX_TOKENS),
                cache_key: Some(self.id.clone()),
                effort: None,
            };
            let summary = tokio::select! {
                s = collect_text(provider.as_ref(), &req) => s,
                _ = cancel.cancelled() => return Compacted::Failed("cancelled".into()),
            };
            // The summary is paid for whether or not it is used.
            if let Ok((_, _, tokens)) = &summary {
                let model_override = self.state.lock().await.model.clone();
                let provider_id = eng.provider_id(model_override.as_deref());
                self.charge(eng, provider_id.as_deref(), model, *tokens)
                    .await;
            }
            match summary {
                // Notes cut off by the length limit lose their last sections, the next steps among them.
                Ok((_, Some(FinishReason::Length), _)) => {
                    return Compacted::Failed("the summary was cut off at its length limit".into())
                }
                Ok((s, _, _)) if !s.trim().is_empty() => break s,
                Ok(_) => return Compacted::Failed("the summary came back empty".into()),
                Err(e) if e.is_context_overflow() && attempt < SUMMARY_ROOM_PERCENT.len() => {
                    tracing::warn!(
                        "the summary request was too long; retrying with less of the history"
                    );
                }
                Err(e) => {
                    tracing::warn!("compaction failed: {e}");
                    return Compacted::Failed(e.to_string());
                }
            }
        };
        let turn_changes = self.turn_changes(eng, &items[..split]).await;
        let (read_files, changed_files) =
            crate::compact::files_touched(&items[..split], &turn_changes, &self.cwd);
        let mut new_items = vec![Item::Summary {
            text: notes.trim().to_string(),
            request,
            read_files,
            changed_files,
            turn_checkpoint: crate::compact::turn_checkpoint(&items, split),
        }];
        new_items.extend(crate::compact::without_reasoning(&items[split..]));
        if let Err(e) = eng.store.rewrite(&self.id, &new_items) {
            tracing::error!("session {}: cannot write compaction: {e:#}", self.id);
            return Compacted::Failed(format!("cannot write the session file: {e:#}"));
        }
        let after: usize = overhead
            + new_items
                .iter()
                .map(crate::compact::estimate)
                .sum::<usize>();
        let mut st = self.state.lock().await;
        // Items added while the summary was written (none in practice: this runs inside the turn) are kept.
        let start = items.len().min(st.items.len());
        let extra: Vec<Item> = st.items.drain(start..).collect();
        st.items = new_items;
        st.items.extend(extra);
        st.context_tokens = 0;
        st.context_len = 0;
        st.compacted = true;
        drop(st);
        // The client's context meter would otherwise show the old size until the next call.
        self.notify(
            client,
            SessionUpdate::UsageUpdate {
                used: after as u64,
                size: window,
                cost: self.cost().await,
            },
        );
        // One the user asked for is reported by the caller, as the answer to the request.
        if !matches!(why, Why::Asked { .. }) {
            self.notify(
                client,
                SessionUpdate::AgentThoughtChunk {
                    content: ContentBlock::text(format!(
                        "[Earlier conversation summarised to free context: about {before} → {after} tokens]"
                    )),
                    message_id: None,
                },
            );
        }
        Compacted::Done { before, after }
    }

    /// About how many tokens a request carries besides the history: the system prompt and tool definitions.
    fn overhead(&self, eng: &Engine, provider: &dyn Provider) -> usize {
        // Counted with plan mode's words, the longer of the two.
        let tools = offered(&self.registry(), provider, eng.config.web_search);
        crate::compact::overhead_tokens(&self.system_prompt(eng, true), &tools)
    }

    /// Drops every reasoning block from the history, for when the provider refuses them; returns whether there
    /// were any. The model then goes on without the reasoning those blocks carried.
    async fn strip_reasoning(&self, eng: &Engine) -> bool {
        let mut st = self.state.lock().await;
        let items = crate::compact::without_reasoning(&st.items);
        if items.len() == st.items.len() {
            return false;
        }
        if let Err(e) = eng.store.rewrite(&self.id, &items) {
            tracing::error!(
                "session {}: cannot write the history without reasoning: {e:#}",
                self.id
            );
        }
        tracing::warn!("session {}: the provider refused earlier reasoning blocks; sending the history without them", self.id);
        st.items = items;
        true
    }

    pub async fn set_mode(&self, mode: &str) -> Result<(), RpcError> {
        if ![MODE_ASK, MODE_FULL_ACCESS, MODE_PLAN].contains(&mode) {
            return Err(RpcError::invalid_params(format!("unknown mode `{mode}`")));
        }
        self.state.lock().await.mode = mode.into();
        Ok(())
    }
}

/// Why plan mode refuses a tool, or `None` when the tool may run there: nothing that changes files runs while
/// planning, and the to-do list waits for the plan to be carried out.
/// The tool definitions a request carries: all of the session's, but `web_search` only where the provider can search
/// the web itself, since elsewhere every call of it would fail. A service speaking Anthropic's or OpenAI's API often
/// leaves the search out, so there it is offered only when the config's `webSearch` asks for it.
fn offered(
    registry: &Registry,
    provider: &dyn Provider,
    web_search: Option<bool>,
) -> Vec<ToolSpec> {
    let searches = match (web_search, provider.search_support()) {
        (Some(false), _) | (_, SearchSupport::None) => false,
        (_, SearchSupport::Own) => true,
        (choice, SearchSupport::Relayed) => choice == Some(true),
    };
    registry
        .specs()
        .into_iter()
        .filter(|t| searches || t.name != codezal_tools::websearch::NAME)
        .collect()
}

/// The tools every session starts with: the built-in ones and `question`, which the session runs itself.
pub(crate) fn base_tools() -> Registry {
    let mut r = Registry::builtin();
    r.add(Arc::new(crate::question::QuestionTool));
    r
}

/// Why a call does not run at all in this turn: plan mode, or a turn that may not change files.
fn refused_by_turn(mode: &str, read_only: bool, tool: &dyn Tool, name: &str) -> Option<String> {
    if mode == MODE_PLAN {
        return refused_in_plan(tool, name);
    }
    (read_only && tool.kind() == ToolKind::Edit).then(|| {
        format!(
            "This turn is a review, so `{name}` does not run: no file is changed during a review. Report the \
             change as a finding instead."
        )
    })
}

fn refused_in_plan(tool: &dyn Tool, name: &str) -> Option<String> {
    if tool.kind() == ToolKind::Edit {
        return Some(format!(
            "Plan mode is on, so `{name}` does not run: no file is changed while planning. Put this change in \
             the plan instead."
        ));
    }
    (name == "update_plan").then(|| {
        "Plan mode is on: give the plan in your answer, inside <proposed_plan> and </proposed_plan>. The to-do \
         list is for carrying it out."
            .to_string()
    })
}

/// The labels of the answers that are kept beyond the call, when they are offered.
struct Kept {
    always: Option<String>,
    never: Option<String>,
}

enum Permission {
    Allow,
    AllowAlways,
    Reject,
    RejectAlways,
    Cancelled,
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

/// About how many tokens the next call starts from: what the last call measured, plus an estimate of what was
/// added after it, which is mostly tool output and can be large. With no measurement (a session just opened or
/// compacted) the whole history is estimated, with `overhead`: the system prompt and tool definitions, which a
/// measurement includes.
fn context_estimate(st: &State, overhead: usize) -> u64 {
    let (base, from) = if st.context_tokens == 0 {
        (overhead as u64, 0)
    } else {
        (st.context_tokens, st.context_len.min(st.items.len()))
    };
    let added: usize = st.items[from..].iter().map(crate::compact::estimate).sum();
    base + added as u64
}

/// Whether the context is full enough to compact on its own.
fn compaction_due(
    st: &State,
    c: &crate::config::Compaction,
    context_window: u64,
    overhead: usize,
) -> bool {
    c.auto && !st.compacted && context_estimate(st, overhead) >= c.threshold(context_window)
}

/// The text of a model call's answer, why it ended, and the tokens it took.
async fn collect_text(
    provider: &dyn codezal_providers::Provider,
    req: &ModelRequest,
) -> Result<(String, Option<FinishReason>, Tokens), ProviderError> {
    let mut stream = provider.stream(req).await?;
    let mut text = String::new();
    let mut tokens = Tokens::default();
    while let Some(ev) = stream.next().await {
        match ev? {
            ModelEvent::TextDelta(t) => text.push_str(&t),
            ModelEvent::Usage {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            } => {
                tokens.input += input_tokens;
                tokens.output += output_tokens;
                tokens.cache_read += cache_read_tokens;
                tokens.cache_write += cache_write_tokens;
            }
            ModelEvent::Finished(r) => return Ok((text, Some(r), tokens)),
            _ => {}
        }
    }
    Ok((text, None, tokens))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompts_arguments_come_by_name_then_in_order() {
        use codezal_tools::mcp::{McpPromptArg, McpPromptDef};
        let arg = |name: &str, required| McpPromptArg {
            name: name.into(),
            description: String::new(),
            required,
        };
        let def = McpPromptDef {
            name: "review".into(),
            description: String::new(),
            arguments: vec![arg("file", true), arg("focus", false)],
        };
        let args = |text| prompt_arguments("mcp:s:review", &def, text);
        let got = args("a.rs look at the errors").unwrap();
        assert_eq!(got["file"], "a.rs");
        assert_eq!(got["focus"], "look at the errors");
        let got = args("focus=speed b.rs").unwrap();
        assert_eq!(
            (got["file"].as_str(), got["focus"].as_str()),
            (Some("b.rs"), Some("speed"))
        );
        assert_eq!(
            args("").unwrap_err(),
            "/mcp:s:review needs file: <file> [focus]"
        );
        let none = McpPromptDef {
            arguments: vec![],
            ..def.clone()
        };
        assert!(prompt_arguments("mcp:s:x", &none, "extra")
            .unwrap_err()
            .contains("left over"));
        assert!(prompt_arguments("mcp:s:x", &none, "").unwrap().is_empty());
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
            offered(&registry, p.as_ref(), choice)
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
            offered(&registry, p.as_ref(), Some(true)).len() + 1,
            registry.specs().len()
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

    #[test]
    fn a_review_turn_refuses_edits_but_not_reads_or_commands() {
        let registry = Registry::builtin();
        let refused = |mode: &str, read_only: bool, name: &str| {
            refused_by_turn(mode, read_only, registry.get(name).unwrap().as_ref(), name)
        };
        for name in ["edit", "write"] {
            let why = refused(MODE_FULL_ACCESS, true, name).unwrap();
            assert!(why.contains("review"), "{why}");
            assert!(refused(MODE_FULL_ACCESS, false, name).is_none());
            assert!(refused(MODE_ASK, false, name).is_none());
            // Plan mode says its own reason.
            assert!(refused(MODE_PLAN, true, name)
                .unwrap()
                .contains("Plan mode"));
        }
        for name in ["read", "bash", "update_plan"] {
            assert!(refused(MODE_ASK, true, name).is_none(), "{name}");
        }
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
            Part::Image { .. } => unreachable!(),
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

    fn none() -> crate::permissions::Rules {
        crate::permissions::Rules::default()
    }

    fn state() -> State {
        State {
            items: vec![],
            title: None,
            model: None,
            mode: MODE_ASK.into(),
            always_allow: HashSet::new(),
            allowed_commands: vec![],
            allowed_folders: vec![],
            allowed_sites: vec![],
            context_tokens: 0,
            context_len: 0,
            compacted: false,
            nested_instructions: HashSet::new(),
            redo: None,
            thinking: None,
            spent: 0.0,
        }
    }

    #[test]
    fn reads_the_compact_command_and_its_focus() {
        let mut s = Session::new(
            "s".into(),
            PathBuf::from("/tmp"),
            vec![],
            None,
            MODE_ASK.into(),
        );
        let text = |t: &str| vec![Part::Text { text: t.into() }];
        assert_eq!(s.compact_command(&text("/compact")), Some(None));
        assert_eq!(
            s.compact_command(&text("  /compact  keep the parser plan \n")),
            Some(Some("keep the parser plan".into()))
        );
        assert_eq!(s.compact_command(&text("/compaction please")), None);
        assert_eq!(s.compact_command(&text("please /compact")), None);
        let with_picture = vec![
            Part::Text {
                text: "/compact".into(),
            },
            Part::Image {
                mime_type: "image/png".into(),
                data: "AAAA".into(),
            },
        ];
        assert_eq!(s.compact_command(&with_picture), None);
        s.parent = Some("p".into());
        assert_eq!(s.compact_command(&text("/compact")), None);
    }

    #[test]
    fn compaction_counts_what_came_after_the_last_call() {
        let c = crate::config::Compaction {
            auto: true,
            reserve_tokens: Some(200),
            keep_recent_tokens: 100,
            max_output_tokens: 0,
        };
        let mut st = state();
        st.items = vec![
            Item::user_text("x".repeat(400)),
            Item::user_text("y".repeat(400)),
        ];
        // Nothing measured yet: the whole history is estimated (200 tokens), with the system prompt and tools.
        assert_eq!(context_estimate(&st, 0), 200);
        assert!(!compaction_due(&st, &c, 1000, 0));
        assert!(compaction_due(&st, &c, 400, 0));
        assert_eq!(context_estimate(&st, 650), 850);
        assert!(compaction_due(&st, &c, 1000, 650));

        // A call measured the first item, system prompt and tools included; a large tool output after it pushes
        // the context over the line.
        st.context_tokens = 700;
        st.context_len = 1;
        assert_eq!(context_estimate(&st, 650), 800);
        assert!(compaction_due(&st, &c, 1000, 0));

        // Not again before a call has measured the compacted history, and never with auto off.
        st.compacted = true;
        assert!(!compaction_due(&st, &c, 1000, 0));
        st.compacted = false;
        let off = crate::config::Compaction { auto: false, ..c };
        assert!(!compaction_due(&st, &off, 1000, 0));
    }

    fn bash(command: &str) -> Request {
        Request {
            tool: Some(command::split(command).map_or(Approval::Once, Approval::Commands)),
            ..Default::default()
        }
    }

    fn tool() -> Request {
        Request {
            tool: Some(Approval::Tool),
            ..Default::default()
        }
    }

    #[test]
    fn always_on_a_command_allows_that_command_only() {
        let mut st = state();
        let offer = Remember::offer(&bash("git push origin main")).unwrap();
        assert_eq!(offer.option_name(), "Always allow `git push *`");
        st.remember("bash", offer);
        assert!(st.allows("bash", &bash("git push --force"), &none()));
        assert!(!st.allows("bash", &bash("git pull"), &none()));
        assert!(!st.allows("bash", &bash("git push && rm -rf x"), &none()));
        assert!(!st.allows("bash", &bash("git push $(rm -rf x)"), &none()));
        assert!(!st.always_allow.contains("bash"));
    }

    #[test]
    fn commands_it_cannot_read_are_never_remembered() {
        let mut st = state();
        assert_eq!(Remember::offer(&bash("sudo rm -rf /")), None);
        assert_eq!(Remember::offer(&bash("echo $(id)")), None);
        assert_eq!(Remember::offer(&bash("ls && sudo rm x")), None);
        st.remember(
            "bash",
            Remember::offer(&bash("cargo build && cargo test")).unwrap(),
        );
        assert!(st.allows("bash", &bash("cargo test -p x; cargo build"), &none()));
        assert!(!st.allows("bash", &bash("cargo build && sudo ls"), &none()));
    }

    #[test]
    fn always_on_a_fetch_allows_that_site_only() {
        let fetch = |site: &str| Request {
            tool: Some(Approval::Site(site.into())),
            ..Default::default()
        };
        let mut st = state();
        let offer = Remember::offer(&fetch("docs.rs")).unwrap();
        assert_eq!(offer.option_name(), "Always allow docs.rs");
        st.remember("web_fetch", offer);
        assert!(st.allows("web_fetch", &fetch("docs.rs"), &none()));
        assert!(!st.allows("web_fetch", &fetch("example.com"), &none()));
        assert!(!st.always_allow.contains("web_fetch"));
    }

    #[test]
    fn other_tools_are_remembered_whole() {
        let mut st = state();
        st.remember("edit", Remember::offer(&tool()).unwrap());
        assert!(st.allows("edit", &tool(), &none()));
        assert!(!st.allows("write", &tool(), &none()));
        let once = Request {
            tool: Some(Approval::Once),
            ..Default::default()
        };
        assert!(!st.allows("edit", &once, &none()));
        let empty = Request {
            tool: Some(Approval::Commands(vec![])),
            ..Default::default()
        };
        assert!(!st.allows("bash", &empty, &none()));
    }

    #[test]
    fn rules_kept_beyond_the_session_allow_as_answers_do() {
        let st = state();
        let rules = crate::permissions::Rules {
            allow: ["edit", "bash(cargo test *)", "web_fetch(docs.rs)"]
                .iter()
                .map(|t| crate::permissions::Rule::parse(t).unwrap())
                .collect(),
            deny: vec![],
        };
        assert!(st.allows("edit", &tool(), &rules));
        assert!(!st.allows("write", &tool(), &rules));
        assert!(st.allows("bash", &bash("cargo test -p x"), &rules));
        assert!(!st.allows("bash", &bash("cargo test && git push"), &rules));
        assert!(st.allows(
            "web_fetch",
            &Request {
                tool: Some(Approval::Site("docs.rs".into())),
                ..Default::default()
            },
            &rules
        ));
    }

    #[test]
    fn never_is_offered_for_one_tool_command_or_site() {
        let never = |tool: &str, req: &Request| Remember::refusal(tool, req).map(|r| r.to_string());
        assert_eq!(never("write", &tool()).as_deref(), Some("write"));
        assert_eq!(
            never("bash", &bash("git push origin main")).as_deref(),
            Some("bash(git push *)")
        );
        assert_eq!(never("bash", &bash("cargo build && git push")), None);
        let mut outside = bash("cat x");
        outside.outside = vec!["/elsewhere/x".into()];
        assert_eq!(never("bash", &outside), None);
        let kept = Remember::offer(&bash("git push origin"))
            .unwrap()
            .rules("bash");
        assert_eq!(kept[0].to_string(), "bash(git push *)");
    }

    #[test]
    fn reading_outside_is_asked_until_its_folder_is_allowed() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = folders::real(tmp.path()).join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let read = |file: &str| Request {
            tool: None,
            outside: vec![notes.join(file)],
            unknown: false,
        };
        let mut st = state();
        assert!(st.allows("read", &Request::default(), &none()));
        assert!(!st.allows("read", &read("a.md"), &none()));
        let offer = Remember::offer(&read("a.md")).unwrap();
        assert_eq!(offer.folders, [notes.as_path()]);
        assert!(offer.option_name().starts_with("Always allow files in "));
        st.remember("read", offer);
        assert!(st.allows("read", &read("b.md"), &none()));
        assert!(st.allows("grep", &read("sub/c.md"), &none()));
        // A command reaching the same folder still needs its own rule.
        let mut cat = bash("cat x");
        cat.outside = vec![notes.join("a.md")];
        assert!(!st.allows("bash", &cat, &none()));
        let offer = Remember::offer(&cat).unwrap();
        assert!(offer
            .option_name()
            .starts_with("Always allow `cat *`; also files in "));
        st.remember("bash", offer);
        assert!(st.allows("bash", &cat, &none()));
        cat.unknown = true;
        assert!(!st.allows("bash", &cat, &none()));
        assert_eq!(Remember::offer(&cat), None);
    }

    #[test]
    fn a_turn_without_a_known_end_runs_to_the_next_message() {
        let user = |c: Option<&str>| Item::User {
            content: Vec::new(),
            checkpoint: c.map(String::from),
        };
        let items = [
            user(Some("t1")),
            Item::Assistant { text: "a".into() },
            // A message steered into the turn has no snapshot of its own.
            user(None),
            user(Some("t2")),
            user(Some("t3")),
        ];
        let ends = HashMap::from([("t1".to_string(), "e1".to_string())]);
        let spans = |off| match turn_spans(&items, &ends, off) {
            crate::snapshot::Scope::Turns(s) => s,
            crate::snapshot::Scope::Paths(_) => unreachable!(),
        };
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            spans(false),
            [
                ("t1".into(), some("e1")),
                ("t2".into(), some("t3")),
                ("t3".into(), None)
            ]
        );
        let ends = HashMap::from([("t3".to_string(), "e3".to_string())]);
        let off = match turn_spans(&items, &ends, true) {
            crate::snapshot::Scope::Turns(s) => s,
            crate::snapshot::Scope::Paths(_) => unreachable!(),
        };
        assert_eq!(off.last(), Some(&("t3".to_string(), None)));
    }
}
