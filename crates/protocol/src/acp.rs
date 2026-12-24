//! ACP v1 request, response and notification bodies.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Method names.
pub mod method {
    pub const INITIALIZE: &str = "initialize";
    pub const AUTHENTICATE: &str = "authenticate";
    pub const SESSION_NEW: &str = "session/new";
    pub const SESSION_LOAD: &str = "session/load";
    pub const SESSION_RESUME: &str = "session/resume";
    pub const SESSION_LIST: &str = "session/list";
    pub const SESSION_CLOSE: &str = "session/close";
    pub const SESSION_DELETE: &str = "session/delete";
    pub const SESSION_PROMPT: &str = "session/prompt";
    pub const SESSION_CANCEL: &str = "session/cancel";
    pub const SESSION_SET_MODE: &str = "session/set_mode";
    pub const SESSION_SET_CONFIG_OPTION: &str = "session/set_config_option";
    pub const SESSION_UPDATE: &str = "session/update";
    pub const SESSION_REQUEST_PERMISSION: &str = "session/request_permission";
    /// Mid-turn steering. Not in ACP v1 itself; this name and shape are what ACP agents share for it.
    pub const SESSION_STEERING: &str = "_session/steering";
    /// Going back to an earlier message of the user's, Codezal's own: the messages there are to go back to
    /// (`{checkpoints: [{index, text, files}]}`), going back to one (`{index, files}` gives `{text, paths}`),
    /// and undoing that until the next message (gives `{paths}`). Going back and redoing send the history anew
    /// as `session/update`s before they answer, as `session/load` does, for the client to show in place of its
    /// own.
    pub const SESSION_CHECKPOINTS: &str = "_codezal/session/checkpoints";
    pub const SESSION_REWIND: &str = "_codezal/session/rewind";
    pub const SESSION_REDO: &str = "_codezal/session/redo";
    /// Opening a branch, Codezal's own: `{sessionId, index}` starts a new session with the conversation before
    /// the user's message at `index` (a place the checkpoints give) and gives `{sessionId, text}`, its id and the
    /// message, for the client to open with `session/load`. The session branched from stays as it was, and no
    /// file is changed. `session/list` names the session a branch came from in `_meta.codezal.branchOf`.
    pub const SESSION_FORK: &str = "_codezal/session/fork";
    /// Opening a branch as ACP's session cursors have it (still unstable there): `{sessionId, cursorId, cwd,
    /// mcpServers}` starts a new session with the conversation before the cursor, one the agent announced with a
    /// `cursor_update` that can `fork`. Another agent's, for a client that declared `session.cursors`.
    pub const SESSION_FORK_AT_CURSOR: &str = "session/fork";
    /// Naming a session, Codezal's own: `{sessionId, title}` gives it that title in place of the one taken from
    /// its first message, said to the client as a `session_info_update`.
    pub const SESSION_RENAME: &str = "_codezal/session/rename";
    /// A session's goal (`/goal`), Codezal's own: `{sessionId, action}` with `action` pause, resume or stop holds,
    /// lifts or drops it without a turn; `session_info_update` tells the change. Resuming lifts the pause only:
    /// the next turn that ends goes back to the goal.
    pub const SESSION_GOAL: &str = "_codezal/session/goal";
    /// A side chat, Codezal's own: `{sessionId}` gives `{sessionId}`, a new session holding that conversation as
    /// it is now (a turn may be running), for the client to open with `session/load`. It runs in plan mode and is
    /// not listed; starting another deletes the one before, and deleting the session deletes it.
    pub const SESSION_SIDE: &str = "_codezal/session/side";
    /// Makes a side chat a session of its own: `{sessionId}`; it is listed and takes the mode new sessions start in.
    pub const SESSION_PROMOTE: &str = "_codezal/session/promote";
    /// Reviews out of sight what the session's last turns changed: `{sessionId}` gives `{review}`, or `null`
    /// when they changed no file.
    pub const SESSION_REVIEW: &str = "_codezal/session/review";
    /// The session's last review with the person's verdicts: `{sessionId}` gives `{review}`.
    pub const SESSION_REVIEWS: &str = "_codezal/session/reviews";
    /// Records whether a review's finding was real: `{sessionId, findingId, verdict: real | falsePositive}`.
    pub const REVIEW_VERDICT: &str = "_codezal/review/verdict";
    /// The memory's notes for a working folder: `{cwd}` gives `{enabled, global, project}`, each `{dir, notes}`,
    /// a note being `{file, name, description, type, body}`.
    pub const MEMORY_LIST: &str = "_codezal/memory/list";
    /// Saves a note: `{cwd, scope: global | project, file?, name, description, type, body}` gives `{note}`.
    pub const MEMORY_SAVE: &str = "_codezal/memory/save";
    /// Deletes a note: `{cwd, scope, file}`.
    pub const MEMORY_REMOVE: &str = "_codezal/memory/remove";
    /// The skills for a working folder: `{cwd}` gives `{dir, skills}`, a skill being `{name, description, path,
    /// scope: project | codezal | user, enabled, commandOnly}`.
    pub const SKILLS_LIST: &str = "_codezal/skills/list";
    /// Turns a skill on or off by name: `{name, enabled}`; it is then left out of the prompt and the commands.
    pub const SKILLS_SET: &str = "_codezal/skills/set";
    /// The settings a client may pick for Codezal, kept beside the config file rather than in it: `{autoTitle,
    /// advisorModel, searxngUrl, defaultMode}`, each `{value, fixed}`, `fixed` when the config file names it, which
    /// wins. `searxngUrl` adds `engine` (the config file's engine, `searxng` or `brave`, when fixed) and
    /// `defaultMode` adds `modes`, the ones this system offers.
    pub const SETTINGS: &str = "_codezal/settings";
    /// Picks one of them: `{key, value}`, `value` null to forget the pick. Gives what `SETTINGS` gives. A new value
    /// holds for sessions opened after it and, for the advisor and the search engine, for the next turn.
    pub const SETTINGS_SET: &str = "_codezal/settings/set";
    /// Every model call summed, from the usage ledger: `{days?}` (30 when left out) gives `{today, month,
    /// monthStart, days, models}`, in the machine's local days. A sum is `{calls, input, output, cacheRead,
    /// cacheWrite, usd, unpriced}`; `usd` leaves out the `unpriced` calls of models without a known price.
    pub const USAGE: &str = "_codezal/usage";
    /// Archiving a session, Codezal's own: `{sessionId, archived}` puts it in the archive or takes it back out.
    /// `session/list` still lists an archived session, with `_meta.codezal.archived` true, and leaves hiding it to
    /// the client. Only a session with some history can be archived, as only those are listed.
    pub const SESSION_ARCHIVE: &str = "_codezal/session/archive";
    /// What a client's status view shows of a session as it is now, Codezal's own: `{sessionId}` gives
    /// `{instructionFiles, mcpServers}`, as `_meta.codezal` of the answer that opened the session holds them then.
    /// An `AGENTS.md` written since, by `/init` for one, is listed without opening the session again.
    pub const SESSION_STATUS: &str = "_codezal/session/status";
    /// Connecting providers from a client, Codezal's own beside `providers/*`, which carry a whole configuration:
    /// the providers Codezal can reach, taking a key typed into the client and checking it before it is kept,
    /// forgetting a key, and the models of the providers reached. `spare` adds a key beside those kept (`true` in
    /// login) or forgets one of them (its place in the list's `spareKeys`, in logout).
    pub const PROVIDERS_REACHABLE: &str = "_codezal/providers";
    pub const PROVIDERS_LOGIN: &str = "_codezal/providers/login";
    pub const PROVIDERS_LOGOUT: &str = "_codezal/providers/logout";
    /// Adds a provider at an address the person gives, with its key if it needs one.
    pub const PROVIDERS_ADD: &str = "_codezal/providers/add";
    /// Removes a provider added with `PROVIDERS_ADD`, with its key: `{providerId}`. One of the config file stays.
    pub const PROVIDERS_REMOVE: &str = "_codezal/providers/remove";
    pub const MODELS: &str = "_codezal/models";
    /// The MCP servers a session in `{cwd?}` could use, Codezal's own: `{servers}`, each `{name, from, what,
    /// notUsed, secrets, signedIn, ownApp, removable}`. `secrets` names a server's variables and headers; their
    /// values are never sent. `ownApp` marks one signed in to with an OAuth app of the person's own. `removable`
    /// marks one added with `MCP_ADD`, which `MCP_REMOVE` takes away.
    pub const MCP_LIST: &str = "_codezal/mcp/list";
    /// Adds an MCP server for new sessions: `{name, command?: [program, args...], url?, env?, headers?, replace?,
    /// oauthClient?}`. `oauthClient`, for a server at a url that does not let codezal register itself, is the
    /// person's own OAuth app, `{clientId, clientSecret?, scope?, host?, port?}`, registered with the address
    /// `http://<host, 127.0.0.1>:<port, MCP_CALLBACK_PORT>/callback`; or `{sameAs, scope?}`, the app kept for
    /// another server. It is kept apart from the server's entry and never sent back.
    pub const MCP_ADD: &str = "_codezal/mcp/add";
    /// Removes an MCP server added with `MCP_ADD`, with its OAuth app and its sign-in: `{name}`.
    pub const MCP_REMOVE: &str = "_codezal/mcp/remove";
    /// Forgets the sign-in kept for an MCP server: `{name}` gives `{signedOut}`.
    pub const MCP_LOGOUT: &str = "_codezal/mcp/logout";
    /// The subagents the model can hand work to in `{cwd?}`: `{agents}`, each `{name, description, model, tools,
    /// path}`, `path` null for a built-in one.
    pub const AGENTS: &str = "_codezal/agents";
    /// How much of its plan a provider still allows, Codezal's own: `{providerId?}`, the provider in use without
    /// one, gives `{providerId, name, supported, windows}`, each window `{id, percent, resetsAt, exceeded}` with `id`
    /// fiveHour, weekly or monthly and `resetsAt` in epoch milliseconds or null. A provider that bills by credit
    /// adds `credit` (`{remaining, limit, spentThisMonth}` in US dollars, `remaining` and `limit` null for a key
    /// without a limit; OpenRouter) or `balance` (`{amount, currency, usable}`; DeepSeek), with no windows; one
    /// that names its plan adds `plan` (Z.ai). Reported now: OpenCode Go, OpenRouter, DeepSeek, Z.ai. A provider
    /// that does not report its limits is `supported: false`; one that fails to is an error.
    pub const QUOTA: &str = "_codezal/quota";
    /// A subagent's work, Codezal's own: `{sessionId, subagentId}` gives `{updates}`, the `session/update`s that
    /// show the subagent session `subagentId` of session `sessionId` as `session/load` would, without opening it.
    /// A `subagent` call names that session in `_meta.codezal.subagentSessionId` once it has one.
    pub const SESSION_HISTORY: &str = "_codezal/session/history";
    /// Stops one subagent, Codezal's own: `{sessionId, toolCallId}`, the `subagent` call that runs it, in the
    /// running turn or in the background. One still waiting for its turn to start never starts. The turn goes on,
    /// and the call ends as cancelled with what the subagent wrote so far; a background one tells its answer as
    /// news, as cancelled.
    pub const SESSION_STOP_SUBAGENT: &str = "_codezal/session/stop_subagent";
    /// Lists the commands the session's `bash` runs in the background, Codezal's own: `{sessionId}` gives
    /// [`JobsResult`]. Ended ones stay listed with how they ended.
    pub const SESSION_JOBS: &str = "_codezal/session/jobs";
    /// Stops a background command and what it started, Codezal's own: `{sessionId, id}` gives `{ended}`, how it
    /// ended.
    pub const SESSION_STOP_JOB: &str = "_codezal/session/stop_job";
    /// Tells the client that a session with no turn running has news for the model, Codezal's own and sent by the
    /// agent as a notification: `{sessionId}`. The news is a background command that ended on its own or the
    /// alarm the model set with `schedule_wakeup`. Sent only to a client that says
    /// `clientCapabilities._meta.codezal.wake: true` in `initialize`, which answers with [`SESSION_WAKE`] when it
    /// can start a turn; the next turn gets the news anyway, so a client may also leave it for that.
    pub const SESSION_WAKEUP: &str = "_codezal/session/wakeup";
    /// Runs a turn for the news of an idle session, Codezal's own: `{sessionId}` gives what `session/prompt`
    /// gives. The news goes to the model as a message, which the client is shown as a `user_message_chunk`; with
    /// no news left, the turn ends at once and adds nothing.
    pub const SESSION_WAKE: &str = "_codezal/session/wake";
    /// Takes back the alarm the model set, Codezal's own: `{sessionId}` gives `{}`.
    pub const SESSION_CANCEL_ALARM: &str = "_codezal/session/cancel_alarm";
    /// Questions from the model to the person, Codezal's own and sent by the agent: [`QuestionRequest`] gives
    /// [`QuestionResponse`]. Sent only to a client that says `clientCapabilities._meta.codezal.question: true` in
    /// `initialize`; any other is asked each question with `session/request_permission`, one option per choice.
    pub const SESSION_QUESTION: &str = "_codezal/session/question";
    /// Provider configuration (unstable in ACP). Secrets travel in `headers` and stay in memory.
    pub const PROVIDERS_SET: &str = "providers/set";
    pub const PROVIDERS_LIST: &str = "providers/list";
    pub const PROVIDERS_DISABLE: &str = "providers/disable";
}

// ---------- content ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        data: String,
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
    },
    ResourceLink {
        uri: String,
        #[serde(default)]
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
    },
    Resource {
        resource: EmbeddedResource,
    },
    #[serde(other)]
    Unsupported,
}

impl ContentBlock {
    pub fn text(s: impl Into<String>) -> Self {
        ContentBlock::Text { text: s.into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedResource {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

// ---------- tool calls ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ToolCallContent {
    Content {
        content: ContentBlock,
    },
    Diff {
        path: String,
        #[serde(default)]
        old_text: Option<String>,
        new_text: String,
    },
    Terminal {
        terminal_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallLocation {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub tool_call_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content: Vec<ToolCallContent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<ToolCallLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<Value>,
    /// Extra data: codezal puts `codezal.parentToolCallId` here for a subagent's calls.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallUpdate {
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<ToolCallContent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<Vec<ToolCallLocation>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<Value>,
    /// Extra data: codezal puts `codezal.parentToolCallId` here for a subagent's calls, and in a permission
    /// question `codezal.askReason`, why auto mode asks about the call, for the client to show with it.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

/// An amount of money: what a session has cost so far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    pub amount: f64,
    /// ISO 4217 code, such as `USD`.
    pub currency: String,
}

// ---------- plan ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub content: String,
    #[serde(default = "default_priority")]
    pub priority: String,
    pub status: String,
}

fn default_priority() -> String {
    "medium".into()
}

// ---------- session updates ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "sessionUpdate",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SessionUpdate {
    UserMessageChunk {
        content: ContentBlock,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        /// `codezal.news: true` on news the agent put in for the model (a background command ended, the alarm went
        /// off), which the person did not write.
        #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
    },
    AgentMessageChunk {
        content: ContentBlock,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        /// What the agent adds of its own, such as `claudeCode.parentToolUseId` on a subagent's words.
        #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
    },
    AgentThoughtChunk {
        content: ContentBlock,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
    },
    ToolCall(ToolCall),
    ToolCallUpdate(ToolCallUpdate),
    Plan {
        entries: Vec<PlanEntry>,
    },
    AvailableCommandsUpdate {
        available_commands: Vec<Value>,
    },
    CurrentModeUpdate {
        current_mode_id: String,
    },
    SessionInfoUpdate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        updated_at: Option<String>,
        /// `codezal.goal`: the session's standing goal (`{text, iter, maxIter, paused}`), or null once it ended,
        /// with `codezal.goalEnded` saying how (`done`, `blocked`, `maxIter`, `stopped`).
        #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
    },
    /// A place in the session a method can act at (ACP's session cursors, still unstable): `anchor` says
    /// where, `{type, messageId | toolCallId, position: "before" | "after"}`, and `capabilities` what can be done
    /// there, as `fork`. Sent only to a client that declared `session.cursors`.
    CursorUpdate {
        cursor_id: String,
        #[serde(default)]
        anchor: Value,
        #[serde(default)]
        capabilities: Value,
    },
    UsageUpdate {
        used: u64,
        size: u64,
        /// What the session has cost so far, when the prices of the models it used are known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost: Option<Cost>,
        /// What the agent adds of its own, such as how much of its plan's limits is used.
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotification {
    pub session_id: String,
    pub update: SessionUpdate,
}

// ---------- requests and responses ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeRequest {
    pub protocol_version: u32,
    #[serde(default)]
    pub client_capabilities: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_info: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvVariable {
    pub name: String,
    pub value: String,
}

/// An MCP server the client asks the session to use. HTTP servers carry `type: "http"`; stdio servers carry no
/// `type` in v1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpServer {
    Http {
        #[serde(rename = "type")]
        kind: String,
        name: String,
        url: String,
        #[serde(default)]
        headers: Vec<HttpHeader>,
    },
    Stdio {
        name: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<EnvVariable>,
        /// Folder to start the server in, relative to the session's; not part of ACP, set only from codezal's
        /// own config. The session's folder when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
}

impl McpServer {
    pub fn name(&self) -> &str {
        match self {
            McpServer::Http { name, .. } | McpServer::Stdio { name, .. } => name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionRequest {
    pub cwd: String,
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSessionRequest {
    pub session_id: String,
    pub cwd: String,
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionIdParams {
    pub session_id: String,
}

/// Parameters of [`method::SESSION_STOP_SUBAGENT`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopSubagentParams {
    pub session_id: String,
    pub tool_call_id: String,
}

/// Parameters of [`method::SESSION_STOP_JOB`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopJobParams {
    pub session_id: String,
    pub id: String,
}

/// What [`method::SESSION_JOBS`] gives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobsResult {
    pub jobs: Vec<Job>,
    /// The alarm the model set with `schedule_wakeup`, while it has not gone off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alarm: Option<Alarm>,
}

/// The alarm of a session, as [`method::SESSION_JOBS`] gives it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Alarm {
    /// Seconds until it goes off.
    pub seconds: f64,
    /// What the model wrote to be told when it goes off.
    pub note: String,
}

/// A background command, as [`method::SESSION_JOBS`] lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    /// Its id, such as `bg1`, which the model reads and stops it by.
    pub id: String,
    pub command: String,
    /// The file its output goes to, the whole of it.
    pub path: String,
    /// How long it has run, or ran once it ended.
    pub seconds: f64,
    /// Bytes of output so far.
    pub bytes: u64,
    /// How it ended, such as "exited with code 0"; absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
}

/// Parameters of [`method::SESSION_HISTORY`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryParams {
    pub session_id: String,
    pub subagent_id: String,
}

/// Parameters of [`method::SESSION_FORK`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkParams {
    pub session_id: String,
    /// The message's place in the history, as the checkpoints give it; the branch holds what was before it. With
    /// none it holds the whole history, to go on after the last reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
}

/// Parameters of [`method::SESSION_RENAME`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameParams {
    pub session_id: String,
    pub title: String,
}

/// Parameters of [`method::SESSION_GOAL`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalParams {
    pub session_id: String,
    pub action: String,
}

/// Parameters of [`method::SESSION_ARCHIVE`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveParams {
    pub session_id: String,
    pub archived: bool,
}

/// Parameters of [`method::SESSION_REWIND`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindParams {
    pub session_id: String,
    /// The message's place in the history, as the checkpoints give it.
    pub index: usize,
    /// Whether the files are put back too.
    #[serde(default)]
    pub files: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequest {
    pub session_id: String,
    pub prompt: Vec<ContentBlock>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    /// Input read from the provider's prompt cache, part of `input_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_read_tokens: Option<u64>,
    /// Input written to the prompt cache, part of `input_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_write_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResponse {
    pub stop_reason: StopReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// `codezal.woke: false` when a `_codezal/session/wake` turn found no news left and did nothing.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModeRequest {
    pub session_id: String,
    pub mode_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetConfigOptionRequest {
    pub session_id: String,
    pub config_id: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub session_id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteeringRequest {
    pub session_id: String,
    pub prompt: Vec<ContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionRequest {
    pub session_id: String,
    pub tool_call: ToolCallUpdate,
    pub options: Vec<PermissionOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PermissionOutcome {
    Cancelled,
    Selected { option_id: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionResponse {
    pub outcome: PermissionOutcome,
    /// Beside a refusal, `codezal.rejectReason`: why, when the client decides by a rule or passes on what the person
    /// said, for the model to be told.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

impl RequestPermissionResponse {
    /// Why the call was refused, when the client said so.
    pub fn reject_reason(&self) -> Option<&str> {
        let reason = self.meta.as_ref()?.pointer("/codezal/rejectReason")?;
        reason.as_str().map(str::trim).filter(|r| !r.is_empty())
    }
}

impl From<PermissionOutcome> for RequestPermissionResponse {
    fn from(outcome: PermissionOutcome) -> Self {
        Self {
            outcome,
            meta: None,
        }
    }
}

/// A choice offered with a [`Question`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOption {
    pub label: String,
    /// What choosing it means, shown under or beside the label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One question of a [`QuestionRequest`]. The person may answer with their own words instead of a choice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub question: String,
    /// A short label for the question, such as "Database".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub options: Vec<QuestionOption>,
    /// Whether more than one choice may be taken.
    #[serde(default)]
    pub multiple: bool,
}

/// Parameters of [`method::SESSION_QUESTION`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRequest {
    pub session_id: String,
    /// The `question` call asking, shown in the session as a tool call.
    pub tool_call_id: String,
    pub questions: Vec<Question>,
    /// `codezal.parentToolCallId` when a subagent asks.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

/// The answer to one question: the labels of the choices taken, and the person's own words if they typed any.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    #[serde(default)]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// What [`method::SESSION_QUESTION`] gives: an answer for each question, in order, or `cancelled` when the person
/// dismissed them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum QuestionResponse {
    Answered { answers: Vec<QuestionAnswer> },
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetProviderRequest {
    pub provider_id: String,
    /// `anthropic` (Messages API), `openai` (Chat Completions) or `_openai-responses` (Responses API).
    pub api_type: String,
    pub base_url: String,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn session_update_shapes_match_the_wire() {
        let u = SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text("hi"),
            message_id: None,
            meta: None,
        };
        assert_eq!(
            serde_json::to_value(&u).unwrap(),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}})
        );
        let t = SessionUpdate::ToolCallUpdate(ToolCallUpdate {
            tool_call_id: "c1".into(),
            status: Some(ToolCallStatus::InProgress),
            ..Default::default()
        });
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"in_progress"})
        );
        let unknown: SessionUpdate =
            serde_json::from_value(json!({"sessionUpdate":"something_new","x":1})).unwrap();
        assert_eq!(unknown, SessionUpdate::Unknown);
    }

    #[test]
    fn mcp_servers_parse_both_transports() {
        let v = json!([
            {"type":"http","name":"h","url":"http://127.0.0.1:1/mcp","headers":[{"name":"Authorization","value":"Bearer x"}]},
            {"name":"s","command":"/bin/echo","args":["a"],"env":[]}
        ]);
        let s: Vec<McpServer> = serde_json::from_value(v).unwrap();
        assert!(matches!(&s[0], McpServer::Http { headers, .. } if headers.len() == 1));
        assert!(matches!(&s[1], McpServer::Stdio { command, .. } if command == "/bin/echo"));
    }

    #[test]
    fn question_shapes_match_the_wire() {
        let r: QuestionResponse = serde_json::from_value(json!({
            "outcome": "answered",
            "answers": [{"selected": ["A"]}, {"selected": [], "text": "mine"}]
        }))
        .unwrap();
        assert_eq!(
            r,
            QuestionResponse::Answered {
                answers: vec![
                    QuestionAnswer {
                        selected: vec!["A".into()],
                        text: None
                    },
                    QuestionAnswer {
                        selected: vec![],
                        text: Some("mine".into())
                    },
                ]
            }
        );
        assert_eq!(
            serde_json::to_value(QuestionResponse::Cancelled).unwrap(),
            json!({"outcome": "cancelled"})
        );
        let q: Question = serde_json::from_value(
            json!({"question": "Which?", "options": [{"label": "a"}, {"label": "b"}]}),
        )
        .unwrap();
        assert!(!q.multiple && q.header.is_none());
    }

    #[test]
    fn permission_outcome_shape() {
        let r: RequestPermissionResponse =
            serde_json::from_value(json!({"outcome":{"outcome":"selected","optionId":"once"}}))
                .unwrap();
        assert_eq!(
            r.outcome,
            PermissionOutcome::Selected {
                option_id: "once".into()
            }
        );
        assert_eq!(r.reject_reason(), None);
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            json!({"outcome":{"outcome":"selected","optionId":"once"}})
        );
    }

    #[test]
    fn a_refusal_may_say_why() {
        let refused = |meta: Value| -> RequestPermissionResponse {
            serde_json::from_value(json!({
                "outcome": {"outcome": "selected", "optionId": "reject"},
                "_meta": meta,
            }))
            .unwrap()
        };
        let why = refused(json!({"codezal": {"rejectReason": " it leaves the project "}}));
        assert_eq!(why.reject_reason(), Some("it leaves the project"));
        for meta in [
            json!({}),
            json!({"codezal": {"rejectReason": "  "}}),
            json!({"codezal": {"rejectReason": 3}}),
        ] {
            assert_eq!(refused(meta).reject_reason(), None);
        }
    }
}
