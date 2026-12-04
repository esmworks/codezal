//! State and input handling.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use codezal_client::{AcpClient, Event};
use codezal_protocol::{
    method, ContentBlock, PermissionOption, PermissionOutcome, PlanEntry, RequestPermissionRequest,
    RequestPermissionResponse, RpcError, SessionUpdate, ToolCallContent, ToolCallStatus, ToolKind,
};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use crate::stream::{Pending, FRAME};

/// Shortest time between two frames: about 60 a second.
const MIN_FRAME: std::time::Duration = std::time::Duration::from_millis(16);
use crate::Options;

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    User(String),
    Agent(String),
    Thought(String),
    Tool {
        id: String,
        title: String,
        kind: Option<ToolKind>,
        /// Shown after the title in a dimmer colour: a command's timeout, the lines a read asked for.
        detail: String,
        status: ToolCallStatus,
        output: String,
        /// How long the call ran, when it ran in this TUI (not for a replayed session).
        took: Option<Duration>,
        /// A subagent's own tool calls, counted on its row rather than shown as calls of their own.
        children: Vec<SubCall>,
        /// A call of the `subagent` tool, drawn as a row of its own rather than as a tool's output.
        subagent: bool,
        /// The subagent's session, where its work can be read, once the agent names it.
        sub_session: Option<String>,
        /// When the subagent started working: subagents called together wait for a free place, and the time
        /// shown is its own.
        started: Option<Instant>,
    },
    Plan(Vec<PlanEntry>),
    /// The logo, the version and the help at the top of the transcript.
    Banner,
    /// The `/help` list: a row per key or command, cut at the screen's edge rather than wrapped, so a long
    /// description cannot push the next name out of its column.
    Help(String),
    Info(String),
    Error(String),
}

/// One tool call of a subagent.
#[derive(Debug, Clone, PartialEq)]
pub struct SubCall {
    pub id: String,
    pub title: String,
    pub status: ToolCallStatus,
}

/// The call a subagent's tool call belongs to, which the agent names in `_meta`.
fn parent_call(meta: Option<&Value>) -> Option<String> {
    meta?
        .pointer("/codezal/parentToolCallId")?
        .as_str()
        .map(str::to_string)
}

impl Entry {
    pub fn is_subagent(&self) -> bool {
        matches!(self, Entry::Tool { subagent: true, .. })
    }
}

/// Whether the agent marks a call as one of the `subagent` tool, and the session it names for it.
fn subagent_meta(meta: Option<&Value>) -> (bool, Option<String>) {
    let Some(m) = meta.and_then(|m| m.get("codezal")) else {
        return (false, None);
    };
    let session = m
        .get("subagentSessionId")
        .and_then(Value::as_str)
        .map(str::to_string);
    (
        m.get("subagent").and_then(Value::as_bool) == Some(true),
        session,
    )
}

/// The text a tool call update carries, for the call's output: its text, and the files it changed.
fn update_text(u: &codezal_protocol::ToolCallUpdate) -> Option<String> {
    u.content.as_ref().map(|c| {
        c.iter()
            .filter_map(|c| match c {
                ToolCallContent::Content {
                    content: ContentBlock::Text { text },
                } => Some(text.clone()),
                ToolCallContent::Diff { path, .. } => Some(format!("changed {path}")),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// A subagent's history, from the updates that replay it, as the entries of its own transcript.
pub fn entries_from(updates: Vec<SessionUpdate>) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for update in updates {
        match update {
            SessionUpdate::UserMessageChunk {
                content: ContentBlock::Text { text },
                ..
            } => match entries.last_mut() {
                Some(Entry::User(s)) => {
                    s.push('\n');
                    s.push_str(&text);
                }
                _ => entries.push(Entry::User(text)),
            },
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::Text { text },
                ..
            } => match entries.last_mut() {
                Some(Entry::Agent(s)) => s.push_str(&text),
                _ => entries.push(Entry::Agent(text)),
            },
            SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::Text { text },
                ..
            } => match entries.last_mut() {
                Some(Entry::Thought(s)) => s.push_str(&text),
                _ => entries.push(Entry::Thought(text)),
            },
            SessionUpdate::ToolCall(t) => entries.push(Entry::Tool {
                id: t.tool_call_id,
                detail: tool_detail(t.kind, t.raw_input.as_ref()),
                kind: t.kind,
                title: t.title,
                status: t.status.unwrap_or(ToolCallStatus::Pending),
                output: String::new(),
                took: None,
                children: Vec::new(),
                subagent: false,
                sub_session: None,
                started: None,
            }),
            SessionUpdate::ToolCallUpdate(u) => {
                let text = update_text(&u);
                let found = entries
                    .iter_mut()
                    .rev()
                    .find(|e| matches!(e, Entry::Tool { id, .. } if *id == u.tool_call_id));
                if let Some(Entry::Tool { status, output, .. }) = found {
                    if let Some(s) = u.status {
                        *status = s;
                    }
                    if let Some(t) = text {
                        *output = t;
                    }
                }
            }
            _ => {}
        }
    }
    entries
}

/// A subagent's work as its own transcript. It is read again from the agent as the subagent goes on, since only
/// its calls, not its text, reach the session's updates.
pub struct SubView {
    /// The `subagent` call in the transcript whose work this is.
    pub call: String,
    /// The session it was opened in: opening another closes the view.
    session: Option<String>,
    pub title: String,
    pub entries: Vec<Entry>,
    /// Shown while there is nothing to show: that it is being read, or why it could not be.
    pub note: Option<String>,
    /// A read is on its way; `again` asks for one more once it comes, as the subagent went on meanwhile.
    fetching: bool,
    again: bool,
}

/// Text being selected with the mouse, in screen cells: where the drag started and where it is now.
#[derive(Clone, Copy)]
pub struct Selection {
    pub anchor: Position,
    pub head: Position,
    /// Set when the button is released after a drag; the next frame copies the cells it covers.
    pub copy: bool,
}

/// What the list of background commands says while there is none.
const NO_JOBS: &str =
    "none: the agent runs a command in the background when it should keep running, as a server";

/// How long the note that text was copied stays on screen.
const FLASH: Duration = Duration::from_secs(2);

pub struct Permission {
    pub request: RequestPermissionRequest,
    reply: oneshot::Sender<RequestPermissionResponse>,
}

/// Results of requests that run in the background.
enum Done {
    Prompt(Result<Value, RpcError>),
    /// The answer to adding a message to the running turn, with the message and its place in the transcript.
    Steer(String, usize, Result<Value, RpcError>),
    /// A session opened, or failed to.
    Loaded {
        id: String,
        r: Result<Value, RpcError>,
        /// Why it could not be put in the mode the one before was in.
        mode_error: Option<String>,
        /// The session left, to go back to if this one did not open.
        back: Option<Previous>,
    },
    /// Sessions for the picker: of every folder, or of this one.
    Listed(bool, Result<Value, RpcError>),
    Deleted(String, Result<Value, RpcError>),
    /// Models of the connected providers, or of the one named.
    Models(Option<String>, Result<Value, RpcError>),
    Providers(Result<Value, RpcError>),
    /// The answer to a key typed for a provider.
    LoggedIn(String, Result<Value, RpcError>),
    LoggedOut(String, Result<Value, RpcError>),
    /// The messages of the session that can be gone back to.
    Checkpoints(Result<Value, RpcError>),
    /// A subagent's work so far, for the call it was asked for.
    History(String, Result<Value, RpcError>),
    /// The answer to stopping one subagent, or one background command.
    Stopped(Result<Value, RpcError>),
    /// The background commands of a session.
    Jobs(String, Result<Value, RpcError>),
    /// The answer to going back (`true`) or to redoing (`false`).
    Rewound(bool, Result<Value, RpcError>),
    /// The files and folders of the working folder, for `@`.
    Files(Vec<String>),
    /// What Ctrl+V found on the clipboard.
    Clipboard(Result<crate::images::Clip, String>),
}

/// How soon a second Esc on an empty input must follow the first to open the list to go back.
const DOUBLE_ESC: std::time::Duration = std::time::Duration::from_millis(600);

/// The mode to switch a new session to: the one chosen before, when there was one and the session did not start
/// in it.
fn mode_to_keep<'a>(before: &'a str, now: &str) -> Option<&'a str> {
    (!before.is_empty() && before != now).then_some(before)
}

/// What the transcript showed of a session left for another.
struct Previous {
    id: String,
    entries: Vec<Entry>,
    title: Option<String>,
}

/// The session to go back to when `failed` did not open: the one left for it, unless another was chosen since
/// (`now` is no longer `failed`), since that later choice is the one to keep.
fn back_to(back: Option<Previous>, failed: &str, now: Option<&str>) -> Option<Previous> {
    back.filter(|_| now == Some(failed))
}

/// The session left by /clear or by opening another, unless there was none or it is the one now open (opening
/// the same session again). It is closed once the other has opened, and gone back to if that fails.
fn session_left(leaving: Option<String>, now: Option<&str>) -> Option<String> {
    leaving.filter(|id| Some(id.as_str()) != now)
}

/// The modes a session state offers, as id, name and description; None when it names none. A mode without a name
/// goes by its id.
fn modes_from(v: &Value) -> Option<Vec<(String, String, String)>> {
    let list = v.pointer("/modes/availableModes")?.as_array()?;
    Some(
        list.iter()
            .filter_map(|m| {
                let id = m.get("id")?.as_str()?;
                let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
                let description = m.get("description").and_then(Value::as_str);
                Some((
                    id.to_string(),
                    name.to_string(),
                    description.unwrap_or_default().to_string(),
                ))
            })
            .collect(),
    )
}

/// The rows of the mode list: each mode's name, with what it does beside it, and `current` marked.
fn mode_rows(modes: &[(String, String, String)], current: &str) -> Vec<crate::picker::Row> {
    modes
        .iter()
        .map(|(id, name, description)| crate::picker::Row {
            id: id.clone(),
            title: name.clone(),
            detail: description.clone(),
            group: String::new(),
            current: id == current,
            deletable: false,
        })
        .collect()
}

/// The rows of the subagent list: each subagent's name and task, and how it stands, the latest first.
/// The subagent call `step` places from `call` among those of the transcript, in their order and going round; none
/// when it is the only one.
fn sibling(entries: &[Entry], call: &str, step: isize) -> Option<String> {
    let calls: Vec<&str> = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Tool {
                id, subagent: true, ..
            } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    let at = calls.iter().position(|c| *c == call)? as isize;
    let n = calls.len() as isize;
    (n > 1).then(|| calls[(at + step).rem_euclid(n) as usize].to_string())
}

fn agent_rows(entries: &[Entry]) -> Vec<crate::picker::Row> {
    entries
        .iter()
        .rev()
        .filter_map(|e| match e {
            Entry::Tool {
                id,
                title,
                status,
                children,
                subagent: true,
                ..
            } => {
                let state = match status {
                    ToolCallStatus::Pending | ToolCallStatus::InProgress => "working",
                    ToolCallStatus::Completed => "done",
                    ToolCallStatus::Failed => "failed",
                };
                let n = children.len();
                let detail = match n {
                    0 => state.to_string(),
                    1 => format!("{state} · 1 call"),
                    _ => format!("{state} · {n} calls"),
                };
                Some(crate::picker::Row {
                    id: id.clone(),
                    title: title.clone(),
                    detail,
                    group: String::new(),
                    current: false,
                    deletable: false,
                })
            }
            _ => None,
        })
        .collect()
}

fn rewind_choice(id: &str, title: &str, detail: &str) -> crate::picker::Row {
    crate::picker::Row {
        id: id.into(),
        title: title.into(),
        detail: detail.into(),
        group: String::new(),
        current: false,
        deletable: false,
    }
}

/// Where the cursor goes on ↑ in a message of several lines (the same column of the line above, or its end), or
/// `None` on the first line. Positions count characters.
fn line_above(input: &str, cursor: usize) -> Option<usize> {
    let before: String = input.chars().take(cursor).collect();
    let line_start = before.rfind('\n')?;
    let col = before[line_start + 1..].chars().count();
    let prev_start = before[..line_start].rfind('\n').map_or(0, |i| i + 1);
    let prev_len = before[prev_start..line_start].chars().count();
    Some(before[..prev_start].chars().count() + col.min(prev_len))
}

/// Where the cursor goes on ↓ in a message of several lines, or `None` on the last line.
fn line_below(input: &str, cursor: usize) -> Option<usize> {
    let chars: Vec<char> = input.chars().collect();
    let cursor = cursor.min(chars.len());
    let after: String = chars[cursor..].iter().collect();
    let line_end = after.find('\n')?;
    let before: String = chars[..cursor].iter().collect();
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
    let next_len = after[line_end + 1..]
        .split('\n')
        .next()
        .map_or(0, |l| l.chars().count());
    Some(cursor + after[..line_end].chars().count() + 1 + col.min(next_len))
}

/// The model of a model value, which may name its provider first (`provider::model`).
pub fn model_label(value: &str) -> &str {
    value.split_once("::").map_or(value, |(_, m)| m)
}

fn model_provider(value: &str) -> Option<&str> {
    value.split_once("::").map(|(p, _)| p)
}

pub struct App {
    pub client: Arc<AcpClient>,
    /// Commands the agent offers (`/skill:<name>`), with their descriptions. They depend only on the folder,
    /// which the TUI never changes, so they are kept across sessions.
    pub commands: Vec<(String, String)>,
    pub cwd: String,
    pub session: Option<String>,
    pub title: Option<String>,
    pub entries: Vec<Entry>,
    /// Answer text received during a turn and not drawn yet.
    pending: Option<Pending>,
    pub draw_cache: std::cell::RefCell<crate::view::DrawCache>,
    /// A subagent's work, shown in place of the transcript until Esc.
    pub sub_view: Option<SubView>,
    pub sub_cache: std::cell::RefCell<crate::view::DrawCache>,
    /// Lines scrolled up from the bottom of the subagent's work, and its rows when last drawn.
    pub sub_scroll: std::cell::Cell<usize>,
    pub sub_rows: std::cell::Cell<usize>,
    /// A background command's output, shown in place of the transcript until Esc.
    pub job_view: Option<crate::jobs::JobView>,
    /// The background commands of `jobs_of`, as last listed; a list is on its way while `jobs_asked`.
    pub jobs: Vec<codezal_protocol::Job>,
    jobs_of: Option<String>,
    jobs_asked: bool,
    /// Seconds counted while something is watched, to list the commands every other one.
    ticks: u64,
    /// For each row of the transcript on screen, the subagent call a click there opens.
    pub targets: std::cell::RefCell<Vec<Option<String>>>,
    /// Tool output shown whole instead of its first or last lines (Ctrl+O).
    pub expand_tools: bool,
    /// When each running tool call started.
    tool_started: HashMap<String, Instant>,
    /// Tokens sent and received over the session's turns in this TUI.
    pub tokens: (u64, u64),
    /// Of the tokens sent, those read from the provider's prompt cache, once a provider has reported any.
    pub cache_read: Option<u64>,
    /// The git branch of the working folder, if it is in a repository.
    pub branch: Option<String>,
    pub input: String,
    /// Cursor position in `input`, in chars.
    pub cursor: usize,
    /// Long pastes, shown in the input as labels.
    pub pastes: crate::paste::Pastes,
    /// Pictures, shown in the input as labels.
    images: crate::images::Images,
    /// The message of the running turn and its place in the transcript, to put back in the input if the agent
    /// refuses it.
    sent: Option<(String, usize)>,
    pub busy: bool,
    /// A rewind or redo is waiting for its answer: nothing is sent until it comes, as the agent would refuse it
    /// and the message would be lost.
    going_back: bool,
    /// Messages to send once the running turn ends, oldest first (Tab during a turn).
    pub queued: Vec<String>,
    /// The messages typed before, for ↑ and ↓.
    history: crate::history::History,
    pub permission: Option<Permission>,
    /// Lines scrolled up from the bottom of the transcript.
    pub scroll_up: std::cell::Cell<usize>,
    /// Rows in the transcript when it was last drawn, to keep your place when text arrives below it.
    pub drawn_rows: std::cell::Cell<usize>,
    pub mode: String,
    /// The mode the session was in before plan mode, offered first for carrying the plan out.
    before_plan: Option<String>,
    pub model: String,
    pub context: Option<(u64, u64)>,
    pub selection: Option<Selection>,
    /// List rows the picker had room for when last drawn: what PgUp and PgDn move.
    pub picker_rows: std::cell::Cell<usize>,
    /// The command list's selected row and the first row it shows.
    pub menu_selected: usize,
    pub menu_first: usize,
    /// Esc closed the command list; typing opens it again.
    menu_hidden: bool,
    /// The working folder's files for `@`, once listed, and when they were last asked for: they are listed again
    /// for an `@` typed a while later, so a file made since is offered.
    files: Option<Vec<String>>,
    files_asked: Option<tokio::time::Instant>,
    /// When Esc was last pressed on an empty input: a second one soon after opens the list to go back.
    last_esc: Option<tokio::time::Instant>,
    /// Where the transcript was last drawn, so a drag starts only on it.
    pub transcript: std::cell::Cell<Rect>,
    /// Text a frame took from the screen to put on the clipboard.
    pub copied: std::cell::RefCell<Option<String>>,
    /// A short note in the input's border, and when it goes away.
    pub flash: Option<(String, tokio::time::Instant)>,
    /// Models the agent offers, from its `configOptions`: the value to send and the name to show.
    pub models: Vec<(String, String)>,
    /// Modes the agent offers, from its `availableModes`: id, name and what the mode does.
    modes: Vec<(String, String, String)>,
    /// The last list of providers the agent sent, for the names and variables the key field shows.
    providers: Vec<Value>,
    /// Where the agent keeps typed keys.
    auth_file: Option<String>,
    /// Open pickers, the one on screen last.
    pub picker: Vec<crate::picker::Screen>,
    quit: bool,
    /// Set when the agent's output ended; the UI then exits and says where the agent's log is.
    agent_gone: bool,
    done_tx: mpsc::UnboundedSender<Done>,
}

/// The line under the word on a new screen: enough to send a first message, and where the rest is. One short line
/// fits a narrow pane whole; the full list would be cut off at its end, where the commands are.
pub const START: &str = "Enter send · Ctrl+J new line · Esc stop · /help keys and commands";

/// The keys `/help` lists, with what each does.
const KEYS: &[(&str, &str)] = &[
    ("Enter", "send; during a turn, add to it"),
    ("Tab", "during a turn, send after it"),
    ("↑↓", "messages typed before, in an empty input"),
    ("↓", "past the last of them, the subagents of the session"),
    ("Ctrl+J", "new line"),
    ("@", "name a file or folder"),
    ("Ctrl+V", "paste a picture from the clipboard"),
    ("Shift+Tab", "next mode: full access, ask, plan"),
    ("Esc", "stop the turn, or clear the input"),
    ("Esc Esc", "go back to an earlier message"),
    ("Ctrl+C", "stop the turn, clear the input, or quit"),
    ("Ctrl+D", "quit when the input is empty"),
    ("wheel, PgUp/PgDn", "scroll"),
    ("Ctrl+Home, Ctrl+End", "oldest, latest"),
    ("Ctrl+O", "show whole tool output"),
    ("drag", "copy text"),
    ("click a subagent", "see its work; or /agents"),
    (
        "in its work",
        "←→ the others, ↑ back, ↓ the list, Esc Esc stop it",
    ),
    (
        "/jobs",
        "commands running in the background: see one's output, Ctrl+D stop one",
    ),
];

/// What `/help` shows: the keys, then the TUI's commands and the agent's, each section in two aligned columns so
/// a name and its description are not read as one run of words.
pub fn help_text(agent: &[(String, String)]) -> String {
    let commands: Vec<(String, &str)> = crate::slash::BUILT_IN
        .iter()
        .map(|(name, args, description)| {
            let name = match args {
                Some(args) => format!("/{name} {args}"),
                None => format!("/{name}"),
            };
            (name, *description)
        })
        .chain(agent.iter().map(|(n, d)| (format!("/{n}"), d.as_str())))
        .collect();
    let keys: Vec<(String, &str)> = KEYS.iter().map(|(k, d)| (k.to_string(), *d)).collect();
    let mut text = String::new();
    for (title, rows) in [("keys", keys), ("commands", commands)] {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(title);
        let width = rows
            .iter()
            .map(|(n, _)| n.chars().count())
            .max()
            .unwrap_or(0);
        for (name, description) in rows {
            let pad = width - name.chars().count();
            // A skill's description can run to a paragraph; its first line is enough to tell what it is for.
            let description = description.lines().next().unwrap_or("");
            text.push_str(&format!("\n  {name}{}  {description}", " ".repeat(pad)));
        }
    }
    text
}

pub async fn run(opts: Options) -> Result<()> {
    let (client, mut events) = AcpClient::spawn(&opts.exe, &["acp"], Some(&opts.log)).await?;
    client
        .initialize()
        .await
        .map_err(|e| anyhow::anyhow!("the agent did not start: {e}"))?;
    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    let history = crate::history::History::load(opts.home.join("prompt-history.jsonl"));
    let images = crate::images::Images::after(history.entries().iter().map(String::as_str));
    let mut app = App {
        client: client.clone(),
        cwd: opts.cwd.display().to_string(),
        session: None,
        title: None,
        entries: vec![Entry::Banner],
        pending: None,
        draw_cache: Default::default(),
        sub_view: None,
        job_view: None,
        jobs: Vec::new(),
        jobs_of: None,
        jobs_asked: false,
        ticks: 0,
        sub_cache: Default::default(),
        sub_scroll: Default::default(),
        sub_rows: Default::default(),
        targets: Default::default(),
        expand_tools: false,
        tool_started: HashMap::new(),
        tokens: (0, 0),
        cache_read: None,
        branch: git_branch(&opts.cwd),
        input: String::new(),
        pastes: Default::default(),
        images,
        sent: None,
        cursor: 0,
        busy: false,
        permission: None,
        scroll_up: Default::default(),
        drawn_rows: Default::default(),
        mode: String::new(),
        before_plan: None,
        modes: Vec::new(),
        model: opts.model.clone().unwrap_or_default(),
        context: None,
        selection: None,
        picker_rows: std::cell::Cell::new(8),
        menu_selected: 0,
        menu_first: 0,
        menu_hidden: false,
        files: None,
        files_asked: None,
        transcript: Default::default(),
        copied: Default::default(),
        flash: None,
        last_esc: None,
        going_back: false,
        queued: Vec::new(),
        history,
        commands: Vec::new(),
        models: Vec::new(),
        providers: Vec::new(),
        auth_file: None,
        picker: Vec::new(),
        quit: false,
        agent_gone: false,
        done_tx,
    };
    match &opts.resume {
        Some(id) => app.load(id.clone()),
        None => {
            app.new_session().await;
        }
    }

    let (key_tx, mut keys) = mpsc::unbounded_channel();
    // crossterm's reads block; they run on their own thread for the life of the process.
    std::thread::spawn(move || {
        while let Ok(ev) = event::read() {
            if key_tx.send(ev).is_err() {
                break;
            }
        }
    });

    let mut frames = tokio::time::interval(FRAME);
    frames.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // A working subagent's row counts its seconds.
    let mut seconds = tokio::time::interval(Duration::from_secs(1));
    seconds.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut terminal = ratatui::init();
    // The wheel scrolls the transcript. Capturing the mouse takes over the terminal's own selection, so the TUI
    // selects and copies what you drag over itself; most terminals still select with Shift (or Option) held.
    // A paste arrives whole, so its newlines do not send the message and a key pasted into the key field
    // reaches only that field.
    let _ =
        ratatui::crossterm::execute!(std::io::stdout(), EnableMouseCapture, EnableBracketedPaste);
    // ratatui's own panic hook restores the screen but not these two modes; left on, the shell would get escape
    // codes for every click and around every paste until `reset`.
    let restore_screen = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = ratatui::crossterm::execute!(
            std::io::stdout(),
            DisableMouseCapture,
            DisableBracketedPaste
        );
        restore_screen(info);
    }));
    // Frames are drawn at most every MIN_FRAME. A fast stream sends many small updates; all that arrive between
    // two frames are applied first and drawn once. Keys are drawn at once, so typing never waits for a frame.
    let mut last_draw: Option<tokio::time::Instant> = None;
    let mut dirty = true;
    let mut urgent = false;
    let result = async {
        loop {
            let due = last_draw.map(|t| t + MIN_FRAME);
            if dirty && (urgent || due.is_none_or(|d| d <= tokio::time::Instant::now())) {
                terminal.draw(|f| crate::view::draw(f, &app))?;
                last_draw = Some(tokio::time::Instant::now());
                dirty = false;
                urgent = false;
                let copied = app.copied.get_mut().take();
                if let Some(text) = copied {
                    app.copy(&text);
                    dirty = true;
                }
            }
            let flash_end = app.flash.as_ref().map(|(_, end)| *end);
            let wake = due.unwrap_or_else(tokio::time::Instant::now);
            tokio::select! {
                Some(ev) = keys.recv() => {
                    // A fast wheel sends dozens of events a second: all that are waiting are applied and drawn
                    // once. Keys are drawn at once so typing never waits; wheel events wait for the next frame.
                    let mut next = Some(ev);
                    while let Some(ev) = next {
                        urgent |= matches!(ev, TermEvent::Key(_));
                        app.on_term(ev).await;
                        next = keys.try_recv().ok();
                    }
                }
                ev = events.recv() => match ev {
                    Some(ev) => {
                        app.on_agent(ev);
                        while let Ok(ev) = events.try_recv() {
                            app.on_agent(ev);
                        }
                    }
                    None => {
                        app.agent_gone = true;
                        break;
                    }
                },
                Some(d) = done_rx.recv() => app.on_done(d),
                _ = frames.tick(), if app.pending.is_some() => app.show_pending(),
                _ = seconds.tick(), if app.subagent_working() || app.watching_jobs() => app.on_second(),
                _ = tokio::time::sleep_until(wake), if dirty => continue,
                _ = tokio::time::sleep_until(flash_end.unwrap_or(wake)), if flash_end.is_some() => {
                    app.flash = None;
                }
            }
            dirty = true;
            app.tidy_view();
            if app.quit || app.agent_gone {
                break;
            }
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    let _ = ratatui::crossterm::execute!(
        std::io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste
    );
    ratatui::restore();
    if let Some(s) = &app.session {
        if app.busy {
            client.cancel(s);
        }
    }
    client.shutdown().await;
    if app.agent_gone {
        anyhow::bail!(
            "the agent stopped unexpectedly; its log is {}",
            opts.log.display()
        );
    }
    result
}

/// Lines the wheel moves per event. Local macOS terminals send one event per line, already sped up by the
/// system; elsewhere, and over SSH, an event is one notch.
/// The cell nearest `at` inside `area`: a drag past the transcript's edge selects up to that edge.
fn clamp(at: Position, area: Rect) -> Position {
    let right = (area.x + area.width).saturating_sub(1).max(area.x);
    let bottom = (area.y + area.height).saturating_sub(1).max(area.y);
    Position::new(at.x.clamp(area.x, right), at.y.clamp(area.y, bottom))
}

fn wheel_lines() -> u16 {
    let ssh = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some());
    if cfg!(target_os = "macos") && !ssh {
        1
    } else {
        3
    }
}

/// What a tool call's arguments add to its title: a command's timeout, the lines a read asks for.
fn tool_detail(kind: Option<ToolKind>, input: Option<&Value>) -> String {
    let Some(input) = input else {
        return String::new();
    };
    let num = |k: &str| input.get(k).and_then(Value::as_u64);
    match kind {
        Some(ToolKind::Execute) => num("timeout")
            .map(|t| format!(" (timeout {t}s)"))
            .unwrap_or_default(),
        Some(ToolKind::Read) => match (num("offset"), num("limit")) {
            (Some(o), Some(l)) => format!(":{o}-{}", o + l.saturating_sub(1)),
            (Some(o), None) => format!(":{o}-"),
            (None, Some(l)) => format!(":1-{l}"),
            (None, None) => String::new(),
        },
        _ => String::new(),
    }
}

/// The branch checked out in the repository holding `dir`, or the short commit when none is.
pub fn git_branch(dir: &std::path::Path) -> Option<String> {
    let mut d = Some(dir);
    while let Some(here) = d {
        let git = here.join(".git");
        let git_dir = if git.is_dir() {
            git
        } else if let Ok(s) = std::fs::read_to_string(&git) {
            // A worktree or submodule: `.git` is a file naming the real folder.
            let p = std::path::PathBuf::from(s.strip_prefix("gitdir:")?.trim());
            if p.is_absolute() {
                p
            } else {
                here.join(p)
            }
        } else {
            d = here.parent();
            continue;
        };
        let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
        let head = head.trim();
        return Some(match head.strip_prefix("ref: refs/heads/") {
            Some(b) => b.to_string(),
            None => head.chars().take(7).collect(),
        });
    }
    None
}

/// The agent's plan mode: the model proposes a plan and changes nothing, and the TUI then offers to carry it out.
const PLAN: &str = "plan";

/// JSON-RPC's code for a request the agent refuses as it stands.
const INVALID_PARAMS: i64 = -32602;

fn error_text(e: &RpcError) -> String {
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

impl App {
    fn info(&mut self, s: impl Into<String>) {
        self.entries.push(Entry::Info(s.into()));
    }

    fn error(&mut self, s: impl Into<String>) {
        self.entries.push(Entry::Error(s.into()));
    }

    fn apply_state(&mut self, v: &Value) {
        if let Some(m) = v.pointer("/modes/currentModeId").and_then(Value::as_str) {
            self.mode = m.into();
        }
        if let Some(modes) = modes_from(v) {
            self.modes = modes;
        }
        if let Some(opts) = v.get("configOptions").and_then(Value::as_array) {
            for o in opts {
                if o.get("id").and_then(Value::as_str) == Some("model") {
                    if let Some(m) = o.get("currentValue").and_then(Value::as_str) {
                        self.model = m.into();
                    }
                    if let Some(list) = o.get("options").and_then(Value::as_array) {
                        self.models = list
                            .iter()
                            .filter_map(|m| {
                                let value = m.get("value")?.as_str()?.to_string();
                                let name = m
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or(model_label(&value))
                                    .to_string();
                                Some((value, name))
                            })
                            .collect();
                    }
                }
            }
        }
        // MCP servers the agent left out, so a broken server is not noticed only by its missing tools.
        if let Some(problems) = v
            .pointer("/_meta/codezal/mcpProblems")
            .and_then(Value::as_array)
        {
            for p in problems.iter().filter_map(Value::as_str) {
                self.error(p.to_string());
            }
        }
    }

    /// Starts a session with the model and the mode of the one before, so a new session does not quietly go
    /// back to the default mode and run tools that were set to ask first. Whether it started.
    async fn new_session(&mut self) -> bool {
        match self
            .client
            .request(
                method::SESSION_NEW,
                json!({"cwd": self.cwd, "mcpServers": []}),
            )
            .await
        {
            Ok(v) => {
                self.session = v["sessionId"].as_str().map(str::to_string);
                self.title = None;
                self.context = None;
                let wanted = self.model.clone();
                let wanted_mode = self.mode.clone();
                self.apply_state(&v);
                if !wanted.is_empty() && wanted != self.model {
                    self.set_model(wanted).await;
                }
                if let Some(mode) = mode_to_keep(&wanted_mode, &self.mode) {
                    let mode = mode.to_string();
                    if let Err(e) = self.request_mode(mode.clone()).await {
                        self.error(format!(
                            "the new session is in mode {}, not {mode}: {e}",
                            self.mode
                        ));
                    }
                }
                true
            }
            Err(e) => {
                self.error(format!("cannot start a session: {}", error_text(&e)));
                false
            }
        }
    }

    /// Asks the agent to close session `id`: its MCP servers stop, and it stays saved for `/sessions`. A close
    /// that fails only leaves it open, so nothing waits for the answer.
    fn close_session(&self, id: String) {
        let client = self.client.clone();
        tokio::spawn(async move {
            let _ = client
                .request(method::SESSION_CLOSE, json!({"sessionId": id}))
                .await;
        });
    }

    async fn set_model(&mut self, model: String) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        match self
            .client
            .request(
                method::SESSION_SET_CONFIG_OPTION,
                json!({"sessionId": sid, "configId": "model", "value": model}),
            )
            .await
        {
            Ok(v) => {
                self.apply_state(&v);
                self.info(format!("model: {}", model_label(&self.model)));
            }
            Err(e) => self.error(error_text(&e)),
        }
    }

    /// Opens session `id` in the mode the one before was in, since the agent opens every session in the default
    /// mode; then closes the one left, whose MCP servers would otherwise keep running. Both wait until it opened,
    /// so a session that fails to open leaves the one before as it was.
    fn load(&mut self, id: String) {
        let leaving = self.session.clone();
        let mode = self.mode.clone();
        let entries = std::mem::replace(&mut self.entries, vec![Entry::Banner]);
        let title = self.title.take();
        // What to show again if `id` does not open: the session left stays open in the agent until then.
        let back =
            session_left(leaving.clone(), Some(&id)).map(|id| Previous { id, entries, title });
        self.pending = None;
        self.session = Some(id.clone());
        self.scroll_up.set(0);
        let (client, tx, cwd) = (self.client.clone(), self.done_tx.clone(), self.cwd.clone());
        tokio::spawn(async move {
            let mut r = client
                .request(
                    method::SESSION_LOAD,
                    json!({"sessionId": id, "cwd": cwd, "mcpServers": []}),
                )
                .await;
            let mut mode_error = None;
            if let Ok(v) = &mut r {
                let now = v
                    .pointer("/modes/currentModeId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(mode) = mode_to_keep(&mode, now) {
                    match client
                        .request(
                            method::SESSION_SET_MODE,
                            json!({"sessionId": id, "modeId": mode}),
                        )
                        .await
                    {
                        Ok(_) => v["modes"]["currentModeId"] = json!(mode),
                        Err(e) => mode_error = Some(format!("not {mode}: {}", error_text(&e))),
                    }
                }
                if let Some(old) = session_left(leaving, Some(&id)) {
                    let _ = client
                        .request(method::SESSION_CLOSE, json!({"sessionId": old}))
                        .await;
                }
            }
            let _ = tx.send(Done::Loaded {
                id,
                r,
                mode_error,
                back,
            });
        });
    }

    fn send_prompt(&mut self, text: String) {
        let Some(sid) = self.session.clone() else {
            self.error("no session; use /new");
            return;
        };
        self.sent = Some((text.clone(), self.entries.len()));
        self.entries.push(Entry::User(text.clone()));
        self.busy = true;
        self.scroll_up.set(0);
        let prompt = self.prompt(text);
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_PROMPT,
                    json!({"sessionId": sid, "prompt": prompt}),
                )
                .await;
            let _ = tx.send(Done::Prompt(r));
        });
    }

    /// Tab during a turn: the message waits for the turn to end. A command cannot wait and is refused.
    fn queue(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() || self.going_back {
            return;
        }
        if text.starts_with('/') {
            self.error("a command cannot wait for the turn; stop it with Esc first");
            return;
        }
        let text = self.pastes.expand(&text);
        self.clear_input();
        self.history.add(&text);
        self.queued.push(text);
    }

    /// When a turn ends: the next waiting message is sent, unless the turn was stopped or failed; then they all go
    /// back into the input, to be sent or changed by hand.
    fn after_turn(&mut self, stopped: bool) {
        // The turn may have started a command in the background, or one may have ended.
        self.fetch_jobs();
        if self.queued.is_empty() {
            return;
        }
        if stopped {
            let mut back = std::mem::take(&mut self.queued);
            if !self.input.trim().is_empty() {
                back.push(self.pastes.expand(&std::mem::take(&mut self.input)));
            }
            self.set_input(back.join("\n"));
            self.info("the waiting messages are back in the input");
        } else {
            let next = self.queued.remove(0);
            self.send_prompt(next);
        }
    }

    /// A message the running turn did not take (it ended or was stopped just then) leaves the place in the
    /// transcript it was shown at. While a turn runs it waits for it to end; otherwise it goes into the input, to
    /// be sent or dropped by hand: the turn may have been stopped on purpose, or the session changed since.
    /// The agent refused the message it was sent, before working on it: it goes back into the input, to be
    /// changed and sent again, and out of the transcript.
    fn refused(&mut self, text: String, at: usize) {
        if matches!(self.entries.get(at), Some(Entry::User(t)) if *t == text) {
            self.entries.remove(at);
        }
        let input = self.pastes.expand(&std::mem::take(&mut self.input));
        let joined = if input.trim().is_empty() {
            text
        } else {
            format!("{text}\n{input}")
        };
        self.set_input(joined);
    }

    fn steer_failed(&mut self, text: String, at: usize, e: &RpcError) {
        // The place it was shown at, unless the transcript was cleared or replaced since.
        if matches!(self.entries.get(at), Some(Entry::User(t)) if *t == text) {
            self.entries.remove(at);
        }
        if self.busy {
            self.queued.insert(0, text);
            self.info(format!(
                "not added to the turn ({}); it is sent when the turn ends",
                error_text(e)
            ));
            return;
        }
        let input = self.pastes.expand(&std::mem::take(&mut self.input));
        let joined = if input.trim().is_empty() {
            text
        } else {
            format!("{text}\n{input}")
        };
        self.set_input(joined);
        self.info(format!(
            "not added to the turn ({}); it is in the input",
            error_text(e)
        ));
    }

    /// ↑: the line above in a message of several lines; on the first line, the message typed before (in an empty
    /// input, or while going through them), or else the start of the input. The transcript scrolls with the wheel
    /// and PgUp/PgDn only.
    fn up(&mut self) {
        if let Some(to) = line_above(&self.input, self.cursor) {
            self.cursor = to;
        } else if self.input.is_empty() || self.history.browsing(&self.input) {
            if let Some(text) = self.history.older(&self.input) {
                self.recall(text);
            }
        } else {
            self.cursor = 0;
        }
    }

    /// ↓: the line below in a message of several lines; on the last line, the message typed after the one shown,
    /// or else the end of the input.
    fn down(&mut self) {
        if let Some(to) = line_below(&self.input, self.cursor) {
            self.cursor = to;
        } else if let Some(text) = self.history.newer(&self.input) {
            self.recall(text);
        } else if self.input.is_empty() && self.entries.iter().any(Entry::is_subagent) {
            self.open_agents();
        } else {
            self.cursor = self.input.chars().count();
        }
    }

    /// Shows a message typed before in the input. A command is shown without its list, which would take the next
    /// ↑ or ↓; typing opens the list again.
    fn recall(&mut self, text: String) {
        self.set_input(text);
        self.menu_hidden = true;
    }

    /// A message as it is sent: its text with the labels as typed, then the picture of each label it holds.
    fn prompt(&self, text: String) -> Vec<ContentBlock> {
        let pictures = self.images.blocks(&text);
        std::iter::once(ContentBlock::text(text))
            .chain(pictures)
            .collect()
    }

    fn steer(&mut self, text: String) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        let at = self.entries.len();
        self.entries.push(Entry::User(text.clone()));
        self.scroll_up.set(0);
        let prompt = self.prompt(text.clone());
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_STEERING,
                    json!({"sessionId": sid, "prompt": prompt}),
                )
                .await;
            let _ = tx.send(Done::Steer(text, at, r));
        });
    }

    async fn command(&mut self, line: &str) {
        let mut parts = line.splitn(2, ' ');
        let cmd = parts.next().unwrap_or_default();
        let arg = parts.next().unwrap_or_default().trim().to_string();
        if self
            .commands
            .iter()
            .any(|(n, _)| cmd.strip_prefix('/') == Some(n.as_str()))
        {
            // The agent's own command: it goes to the agent as the message.
            if self.busy {
                self.error("a turn is running; stop it with Esc first");
            } else {
                self.send_prompt(line.to_string());
            }
            return;
        }
        if self.busy && !matches!(cmd, "/help" | "/agents" | "/jobs" | "/quit" | "/exit") {
            self.error("a turn is running; stop it with Esc first");
            return;
        }
        match cmd {
            "/help" => self.entries.push(Entry::Help(help_text(&self.commands))),
            "/quit" | "/exit" => self.quit = true,
            // Both start a session with the same model and mode. /new leaves the one before open; /clear closes
            // it, which stops its MCP servers, once the new one has started.
            "/new" | "/clear" => {
                let leaving = self.session.clone();
                self.entries = vec![Entry::Banner];
                self.pending = None;
                if !self.new_session().await {
                    return;
                }
                if cmd == "/clear" {
                    if let Some(old) = session_left(leaving, self.session.as_deref()) {
                        self.close_session(old);
                    }
                    self.info("new session; the last one is closed, and /sessions opens it again");
                } else {
                    self.info("new session");
                }
            }
            "/sessions" | "/resume" if arg.is_empty() => self.open_sessions(false),
            "/rewind" => self.open_rewind(),
            "/redo" => self.redo(),
            // `/load <id>` is the older name, still taken but no longer listed.
            "/load" | "/resume" => {
                if arg.is_empty() {
                    self.error("usage: /resume <session id>; /sessions lists them");
                    return;
                }
                self.load(arg);
            }
            "/mode" if arg.is_empty() => self.open_modes(),
            "/agents" => self.open_agents(),
            "/jobs" => self.open_jobs(),
            "/mode" => self.set_mode(arg).await,
            "/providers" | "/login" => self.open_providers(),
            "/model" => {
                if arg.is_empty() {
                    self.open_models(None);
                } else {
                    self.set_model(arg).await;
                }
            }
            _ => self.error(format!("unknown command {cmd}; /help lists them")),
        }
    }

    fn answer_permission(&mut self, kind: &str) {
        let Some(outcome) = self
            .permission
            .as_ref()
            .and_then(|p| permission_answer(&p.request.options, kind))
        else {
            return;
        };
        if let Some(p) = self.permission.take() {
            let _ = p.reply.send(RequestPermissionResponse { outcome });
        }
    }

    /// Opens the model picker: of every connected provider, or of `provider` alone. It shows what the session
    /// already offers at once and fills in what the providers list when they answer.
    fn open_models(&mut self, provider: Option<String>) {
        use crate::picker::{Kind, Row, Screen};
        let title = match &provider {
            Some(id) => format!("Models · {}", self.provider_name(id)),
            None => "Models".to_string(),
        };
        let mut screen = Screen::new(Kind::Model, title);
        screen.provider = provider.clone();
        let mut known = self.models.clone();
        if !self.model.is_empty() && !known.iter().any(|(v, _)| *v == self.model) {
            known.insert(
                0,
                (self.model.clone(), model_label(&self.model).to_string()),
            );
        }
        let rows: Vec<Row> = known
            .into_iter()
            .filter(|(v, _)| provider.is_none() || model_provider(v) == provider.as_deref())
            .map(|(value, _)| Row {
                current: value == self.model,
                title: model_label(&value).to_string(),
                group: model_provider(&value)
                    .map(|p| self.provider_name(p))
                    .unwrap_or_default(),
                detail: String::new(),
                deletable: false,
                id: value,
            })
            .collect();
        screen.set_rows(rows);
        screen.loading = true;
        screen.info = Some("asking the providers for their models…".into());
        self.picker.push(screen);
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        let params = match &provider {
            Some(id) => json!({"providerId": id}),
            None => json!({}),
        };
        tokio::spawn(async move {
            let r = client.request(method::MODELS, params).await;
            let _ = tx.send(Done::Models(provider, r));
        });
    }

    /// Rows for the model picker from a `_codezal/models` answer, and what went wrong asking each provider.
    fn model_rows(&self, v: &Value) -> (Vec<crate::picker::Row>, Vec<String>) {
        let mut rows = Vec::new();
        let mut problems = Vec::new();
        for p in v["providers"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let name = p["name"].as_str().unwrap_or_default().to_string();
            if let Some(e) = p["error"].as_str() {
                problems.push(format!("{name}: {e}"));
            }
            for m in p["models"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                let Some(value) = m["value"].as_str() else {
                    continue;
                };
                rows.push(crate::picker::Row {
                    id: value.to_string(),
                    title: m["id"].as_str().unwrap_or(model_label(value)).to_string(),
                    detail: m["name"].as_str().unwrap_or_default().to_string(),
                    group: name.clone(),
                    current: value == self.model,
                    deletable: false,
                });
            }
        }
        (rows, problems)
    }

    /// What the agent calls provider `id`.
    fn provider_name(&self, id: &str) -> String {
        self.providers
            .iter()
            .find(|p| p["providerId"] == id)
            .and_then(|p| p["name"].as_str())
            .unwrap_or(id)
            .to_string()
    }

    fn open_providers(&mut self) {
        self.picker.push(crate::picker::Screen::new(
            crate::picker::Kind::Providers,
            "Providers",
        ));
        self.list_providers();
    }

    fn list_providers(&self) {
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client.request(method::PROVIDERS_REACHABLE, json!({})).await;
            let _ = tx.send(Done::Providers(r));
        });
    }

    fn provider_rows(&self) -> Vec<crate::picker::Row> {
        let mut rows: Vec<crate::picker::Row> = self
            .providers
            .iter()
            .filter_map(|p| {
                let id = p["providerId"].as_str()?.to_string();
                let var = p["envVar"].as_str();
                let (connected, detail) = match (p["key"].as_str(), var) {
                    (Some("saved"), _) => (true, "✓ key saved".to_string()),
                    (Some("env"), Some(var)) => (true, format!("✓ ${var}")),
                    (Some("client"), _) => (true, "✓ set by the client".to_string()),
                    (Some("none"), None) => (true, "✓ no key needed".to_string()),
                    (Some("none"), Some(var)) => (false, format!("${var} is not set")),
                    _ => (false, String::new()),
                };
                Some(crate::picker::Row {
                    title: p["name"].as_str().unwrap_or(&id).to_string(),
                    detail,
                    group: if connected {
                        "Connected"
                    } else {
                        "Not connected"
                    }
                    .to_string(),
                    current: p["active"].as_bool().unwrap_or(false),
                    deletable: p["key"] == "saved",
                    id,
                })
            })
            .collect();
        // Connected ones first, each group in the agent's order.
        rows.sort_by_key(|r| r.group != "Connected");
        rows
    }

    /// Asks for provider `id`'s key.
    fn open_key(&mut self, id: &str) {
        let name = self.provider_name(id);
        let file = self.auth_file.as_deref().unwrap_or("auth.json");
        let mut prompt = vec![
            format!("Paste or type the API key for {name}."),
            format!("It is checked with {name} before it is kept,"),
            format!(
                "in {}, which only you can read.",
                crate::view::home_relative(file)
            ),
        ];
        if let Some(var) = self
            .providers
            .iter()
            .find(|p| p["providerId"] == id)
            .and_then(|p| p["envVar"].as_str())
        {
            prompt.push(format!("Or set ${var} in your shell instead."));
        }
        self.picker
            .push(crate::picker::Screen::key_field(id, &name, prompt));
    }

    /// The list of the agent's modes, the one on marked and chosen.
    fn open_modes(&mut self) {
        if self.modes.is_empty() {
            self.error("the agent offers no modes to choose from");
            return;
        }
        let mut screen = crate::picker::Screen::new(crate::picker::Kind::Mode, "Mode");
        screen.set_rows(mode_rows(&self.modes, &self.mode));
        self.picker.push(screen);
    }

    async fn set_mode(&mut self, id: String) {
        match self.request_mode(id).await {
            Ok(()) => self.info(format!("mode: {}", self.mode)),
            Err(e) => self.error(e),
        }
    }

    /// Switches the session to mode `id` without a word in the transcript.
    async fn request_mode(&mut self, id: String) -> Result<(), String> {
        let Some(sid) = self.session.clone() else {
            return Err("no session".into());
        };
        self.client
            .request(
                method::SESSION_SET_MODE,
                json!({"sessionId": sid, "modeId": id}),
            )
            .await
            .map_err(|e| error_text(&e))?;
        if id == PLAN && self.mode != PLAN {
            self.before_plan = Some(std::mem::take(&mut self.mode));
        }
        self.mode = id;
        Ok(())
    }

    /// Shift+Tab: the next of the agent's modes, round to the first after the last.
    async fn next_mode(&mut self) {
        if self.modes.is_empty() {
            self.error("the agent offers no modes to choose from");
            return;
        }
        let at = self.modes.iter().position(|(id, ..)| *id == self.mode);
        let next = self.modes[at.map_or(0, |i| (i + 1) % self.modes.len())]
            .0
            .clone();
        self.set_mode(next).await;
    }

    /// Whether the turn that just ended gave a plan in plan mode: an answer since the last message that holds
    /// one between `<proposed_plan>` lines.
    fn plan_proposed(&self) -> bool {
        self.mode == PLAN
            && self
                .entries
                .iter()
                .rev()
                .take_while(|e| !matches!(e, Entry::User(_)))
                .any(|e| matches!(e, Entry::Agent(t) if t.contains("<proposed_plan>")))
    }

    /// Asks whether to carry the plan out: in the mode the session was in before planning (offered first), in
    /// the other, or not yet.
    fn offer_plan(&mut self) {
        let before = self
            .before_plan
            .clone()
            .filter(|m| m != PLAN)
            .unwrap_or_else(|| "ask".to_string());
        let mut screen =
            crate::picker::Screen::new(crate::picker::Kind::Plan, "Carry out the plan?");
        let rows = [
            ("ask", "Yes, asking before changes", "ask mode"),
            ("full-access", "Yes, with full access", "full-access mode"),
            (PLAN, "No, keep planning", "say what to change"),
        ];
        screen.set_rows(
            rows.iter()
                .filter(|(id, ..)| *id == PLAN || self.modes.iter().any(|(m, ..)| m == id))
                .map(|(id, title, detail)| crate::picker::Row {
                    id: id.to_string(),
                    title: title.to_string(),
                    detail: detail.to_string(),
                    group: String::new(),
                    current: *id == before,
                    deletable: false,
                })
                .collect(),
        );
        self.picker.push(screen);
    }

    /// The subagents of this session, the latest first, to open one's work.
    fn open_agents(&mut self) {
        let rows = agent_rows(&self.entries);
        if rows.is_empty() {
            self.error("no subagent has run in this session");
            return;
        }
        let mut screen = crate::picker::Screen::new(crate::picker::Kind::Agents, "Subagents");
        screen.set_rows(rows);
        self.picker.push(screen);
    }

    /// Opens the list of the session's messages to go back to.
    fn open_rewind(&mut self) {
        let Some(sid) = self.session.clone() else {
            self.error("no session to go back in");
            return;
        };
        if self.busy {
            self.error("stop the turn first (Esc), then go back");
            return;
        }
        if self.going_back {
            return;
        }
        self.picker.push(crate::picker::Screen::new(
            crate::picker::Kind::Rewind,
            "Go back to a message",
        ));
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(method::SESSION_CHECKPOINTS, json!({"sessionId": sid}))
                .await;
            let _ = tx.send(Done::Checkpoints(r));
        });
    }

    /// The rows of the list to go back: the newest message first, with whether its files can be put back.
    fn checkpoint_rows(v: &Value) -> Vec<crate::picker::Row> {
        let list = v["checkpoints"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        list.iter()
            .rev()
            .filter_map(|c| {
                let index = c["index"].as_u64()?;
                let text = c["text"].as_str().unwrap_or_default();
                let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                let files = c["files"].as_bool().unwrap_or(false);
                Some(crate::picker::Row {
                    id: index.to_string(),
                    title: first.trim().to_string(),
                    detail: if files { "files".into() } else { String::new() },
                    group: String::new(),
                    current: false,
                    deletable: false,
                })
            })
            .collect()
    }

    /// Goes back to the message at `index`, with its files or without. The agent sends the history anew before
    /// it answers, so the transcript is cleared first.
    fn rewind(&mut self, index: usize, files: bool) {
        self.picker.clear();
        let Some(sid) = self.session.clone() else {
            return;
        };
        self.entries = vec![Entry::Banner];
        self.pending = None;
        self.scroll_up.set(0);
        self.going_back = true;
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_REWIND,
                    json!({"sessionId": sid, "index": index, "files": files}),
                )
                .await;
            let _ = tx.send(Done::Rewound(true, r));
        });
    }

    /// Shows the answer to going back (`back`) or to redoing.
    fn rewound(&mut self, back: bool, r: Result<Value, RpcError>) {
        match r {
            Ok(v) => {
                let files = v["paths"].as_array().map_or(0, Vec::len);
                let files = match files {
                    0 => "no file changed".to_string(),
                    1 => "1 file changed".to_string(),
                    n => format!("{n} files changed"),
                };
                if back {
                    // What was typed while waiting stays; the message gone back to goes in only an empty input.
                    let text = v["text"].as_str().unwrap_or_default();
                    let put_back = self.input.trim().is_empty() && !text.is_empty();
                    if put_back {
                        self.set_input(text.to_string());
                    }
                    let where_ = if put_back {
                        " · the message is in the input to send again"
                    } else {
                        ""
                    };
                    self.info(format!("went back; {files}{where_} · /redo undoes this"));
                } else {
                    self.info(format!("redone; {files}"));
                }
            }
            Err(e) => {
                let what = if back {
                    "cannot go back"
                } else {
                    "cannot redo"
                };
                // The transcript was cleared for the history the agent would have sent; show it again.
                if let Some(sid) = self.session.clone() {
                    self.load(sid);
                }
                self.error(format!("{what}: {}", error_text(&e)));
            }
        }
    }

    /// Undoes the last rewind, if nothing was sent since.
    fn redo(&mut self) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        if self.busy {
            self.error("stop the turn first (Esc)");
            return;
        }
        if self.going_back {
            return;
        }
        self.entries = vec![Entry::Banner];
        self.pending = None;
        self.scroll_up.set(0);
        self.going_back = true;
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(method::SESSION_REDO, json!({"sessionId": sid}))
                .await;
            let _ = tx.send(Done::Rewound(false, r));
        });
    }

    /// Opens the session picker, or switches the open one between this folder and all of them.
    fn open_sessions(&mut self, all: bool) {
        let kind = crate::picker::Kind::Sessions { all };
        let title = if all {
            "Sessions · all folders"
        } else {
            "Sessions · this folder"
        };
        let screen = crate::picker::Screen::new(kind, title);
        match self.picker.last_mut() {
            Some(top) if matches!(top.kind, crate::picker::Kind::Sessions { .. }) => *top = screen,
            _ => self.picker.push(screen),
        }
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        let params = if all {
            json!({})
        } else {
            json!({"cwd": self.cwd})
        };
        tokio::spawn(async move {
            let r = client.request(method::SESSION_LIST, params).await;
            let _ = tx.send(Done::Listed(all, r));
        });
    }

    fn session_rows(&self, v: &Value, all: bool) -> Vec<crate::picker::Row> {
        let now = chrono::Local::now();
        v["sessions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|s| {
                let id = s["sessionId"].as_str()?.to_string();
                let when = s["updatedAt"]
                    .as_str()
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .map(|t| t.with_timezone(&chrono::Local));
                // Right-aligned to the same width, so the ages line up whatever is beside them.
                let mut detail = format!(
                    "{:>3}",
                    when.map(|t| crate::picker::age((now - t).num_seconds()))
                        .unwrap_or_default()
                );
                if all {
                    if let Some(cwd) = s["cwd"].as_str() {
                        detail = format!("{}  {detail}", crate::view::home_relative(cwd));
                    }
                }
                let group = when
                    .map(|t| (now.date_naive() - t.date_naive()).num_days())
                    .map(crate::picker::day_group)
                    .unwrap_or("Earlier");
                let current = self.session.as_deref() == Some(id.as_str());
                Some(crate::picker::Row {
                    current,
                    deletable: !current,
                    title: s["title"].as_str().unwrap_or("(untitled)").to_string(),
                    id,
                    detail,
                    group: group.to_string(),
                })
            })
            .collect()
    }

    /// Keys while a picker is open: the picker takes them all.
    async fn on_picker_key(&mut self, key: KeyEvent) {
        use crate::picker::{Action, Kind};
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.picker.clear();
            return;
        }
        let page = self.picker_rows.get();
        let Some(top) = self.picker.last_mut() else {
            return;
        };
        let kind = top.kind;
        match top.key(key, page) {
            Action::None => {}
            Action::Back => {
                self.picker.pop();
            }
            Action::Toggle => {
                if let Kind::Sessions { all } = kind {
                    self.open_sessions(!all);
                }
            }
            Action::Delete(id) if kind == Kind::Jobs => self.stop_job(id),
            Action::Delete(id) if kind == Kind::Providers => {
                let (client, tx) = (self.client.clone(), self.done_tx.clone());
                tokio::spawn(async move {
                    let r = client
                        .request(method::PROVIDERS_LOGOUT, json!({"providerId": id}))
                        .await;
                    let _ = tx.send(Done::LoggedOut(id, r));
                });
            }
            Action::Delete(id) => {
                let (client, tx) = (self.client.clone(), self.done_tx.clone());
                tokio::spawn(async move {
                    let r = client
                        .request(method::SESSION_DELETE, json!({"sessionId": id}))
                        .await;
                    let _ = tx.send(Done::Deleted(id, r));
                });
            }
            Action::Providers => self.open_providers(),
            Action::NewKey(id) => self.open_key(&id),
            Action::Typed(model) => {
                // A typed model goes to the provider of the list, else to the one in use.
                let provider = top
                    .provider
                    .clone()
                    .or_else(|| model_provider(&self.model).map(str::to_string));
                let value = match provider {
                    Some(p) if !model.contains("::") => format!("{p}::{model}"),
                    _ => model,
                };
                self.picker.clear();
                self.set_model(value).await;
            }
            Action::Submit(key) => {
                let Some(id) = top.provider.clone() else {
                    return;
                };
                top.loading = true;
                top.note = None;
                top.info = Some(format!(
                    "checking the key with {}…",
                    top.title.trim_end_matches(" key")
                ));
                let (client, tx) = (self.client.clone(), self.done_tx.clone());
                tokio::spawn(async move {
                    let r = client
                        .request(
                            method::PROVIDERS_LOGIN,
                            json!({"providerId": id, "apiKey": key}),
                        )
                        .await;
                    let _ = tx.send(Done::LoggedIn(id, r));
                });
            }
            Action::Pick(id) => match kind {
                Kind::Model => {
                    self.picker.clear();
                    if id != self.model {
                        self.set_model(id).await;
                    }
                }
                Kind::Mode => {
                    self.picker.clear();
                    if id != self.mode {
                        self.set_mode(id).await;
                    }
                }
                Kind::Agents => {
                    self.picker.clear();
                    self.open_subagent(id);
                }
                Kind::Jobs => {
                    self.picker.clear();
                    self.open_job(id);
                }
                Kind::Sessions { .. } => {
                    self.picker.clear();
                    if self.session.as_deref() != Some(id.as_str()) {
                        self.load(id);
                    }
                }
                Kind::Providers => {
                    let connected = top.selected_row().is_some_and(|r| r.group == "Connected");
                    if connected {
                        self.open_models(Some(id));
                    } else {
                        self.open_key(&id);
                    }
                }
                Kind::Key => {}
                Kind::Rewind => {
                    let Ok(index) = id.parse::<usize>() else {
                        return;
                    };
                    if top.selected_row().is_some_and(|r| r.detail == "files") {
                        let mut how = crate::picker::Screen::new(
                            Kind::RewindHow { index },
                            "Go back with the files?",
                        );
                        how.set_rows(vec![
                            rewind_choice("files", "Conversation and files", "as before it"),
                            rewind_choice("talk", "Conversation only", "files stay"),
                        ]);
                        self.picker.push(how);
                    } else {
                        self.rewind(index, false);
                    }
                }
                Kind::RewindHow { index } => self.rewind(index, id == "files"),
                Kind::Plan => {
                    self.picker.clear();
                    if id == PLAN {
                        self.info("still planning; say what to change");
                    } else {
                        match self.request_mode(id).await {
                            Ok(()) => self.send_prompt("Carry out the plan.".to_string()),
                            Err(e) => self.error(e),
                        }
                    }
                }
            },
        }
    }

    async fn on_term(&mut self, ev: TermEvent) {
        if let (TermEvent::Mouse(m), Some(top)) = (&ev, self.picker.last_mut()) {
            let code = match m.kind {
                MouseEventKind::ScrollUp => KeyCode::Up,
                MouseEventKind::ScrollDown => KeyCode::Down,
                _ => return,
            };
            top.key(KeyEvent::new(code, KeyModifiers::NONE), 0);
            return;
        }
        if let TermEvent::Mouse(m) = &ev {
            let at = Position::new(m.column, m.row);
            match m.kind {
                MouseEventKind::ScrollUp => {
                    self.selection = None;
                    self.scroll(wheel_lines() as isize);
                }
                MouseEventKind::ScrollDown => {
                    self.selection = None;
                    self.scroll(-(wheel_lines() as isize));
                }
                // A click without a drag on a subagent's row opens its work.
                MouseEventKind::Up(MouseButton::Left)
                    if self.sub_view.is_none()
                        && self.permission.is_none()
                        && self.selection.is_some_and(|s| s.head == s.anchor) =>
                {
                    self.selection = None;
                    let area = self.transcript.get();
                    let call = area
                        .contains(at)
                        .then(|| self.targets.borrow().get((at.y - area.y) as usize).cloned())
                        .flatten()
                        .flatten();
                    if let Some(call) = call {
                        self.open_subagent(call);
                    }
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    self.selection = self.transcript.get().contains(at).then_some(Selection {
                        anchor: at,
                        head: at,
                        copy: false,
                    });
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Some(s) = &mut self.selection {
                        s.head = clamp(at, self.transcript.get());
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => match &mut self.selection {
                    // A click without a drag selects nothing.
                    Some(s) if s.head == s.anchor => self.selection = None,
                    Some(s) => s.copy = true,
                    None => {}
                },
                _ => {}
            }
            return;
        }
        if let TermEvent::Resize(..) = ev {
            self.selection = None;
            return;
        }
        if let TermEvent::Paste(text) = &ev {
            if self.permission.is_some() {
                return;
            }
            if let Some(top) = self.picker.last_mut() {
                top.paste(text);
            } else {
                self.paste(&text.replace("\r\n", "\n").replace('\r', "\n"));
            }
            return;
        }
        let TermEvent::Key(key) = ev else { return };
        if key.kind != KeyEventKind::Press {
            return;
        }
        self.selection = None;
        if self.permission.is_some() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Enter => self.answer_permission("allow_once"),
                KeyCode::Char('a') => self.answer_permission("allow_always"),
                KeyCode::Char('n') | KeyCode::Esc => self.answer_permission("reject_once"),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.answer_permission("reject_once");
                    self.stop();
                }
                _ => {}
            }
            return;
        }
        self.on_key(key).await;
    }

    fn copy(&mut self, text: &str) {
        if let Some(s) = &mut self.selection {
            s.copy = false;
        }
        if text.is_empty() {
            return;
        }
        crate::clipboard::copy(text);
        let n = text.chars().count();
        let note = format!(
            "copied {n} char{} to clipboard",
            if n == 1 { "" } else { "s" }
        );
        self.flash = Some((note, tokio::time::Instant::now() + FLASH));
    }

    fn stop(&mut self) {
        if let (true, Some(s)) = (self.busy, &self.session) {
            self.client.cancel(s);
        }
    }

    /// What is listed above the input: the commands that match the `/` word being typed, or the files that match
    /// the `@` word the cursor is in, or nothing.
    pub fn menu(&self) -> Vec<crate::slash::Item> {
        if self.menu_hidden {
            return Vec::new();
        }
        if !self.input.contains('\n') {
            let commands = crate::slash::matches(&self.input, &self.commands);
            if !commands.is_empty() {
                return commands;
            }
        }
        match (self.mention(), &self.files) {
            (Some((_, query)), Some(files)) => crate::mention::matches(query, files),
            _ => Vec::new(),
        }
    }

    /// The `@` word the cursor is in: where it starts, in bytes, and what is typed after the `@`.
    fn mention(&self) -> Option<(usize, &str)> {
        crate::mention::token(&self.input, self.byte_at(self.cursor))
    }

    /// Lists the working folder's files in the background when an `@` word is being typed and they were not
    /// listed a moment ago.
    fn want_files(&mut self) {
        const FRESH: std::time::Duration = std::time::Duration::from_secs(10);
        if self.mention().is_none() {
            return;
        }
        let now = tokio::time::Instant::now();
        if self.files_asked.is_some_and(|t| now - t < FRESH) {
            return;
        }
        self.files_asked = Some(now);
        let (root, tx) = (std::path::PathBuf::from(&self.cwd), self.done_tx.clone());
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(Done::Files(crate::mention::list(&root)));
        });
    }

    /// Puts `path` in place of the `@` word the cursor is in; false when the word already is that path.
    fn choose_file(&mut self, path: &str) -> bool {
        let Some((start, _)) = self.mention() else {
            return false;
        };
        let end = crate::mention::word_end(&self.input, start);
        let text = crate::mention::insertion(path);
        if self.input[start..end] == *text.trim_end() {
            return false;
        }
        self.input.replace_range(start..end, &text);
        self.cursor = self.input[..start + text.len()].chars().count();
        self.edited();
        true
    }

    /// Keys the command list takes while it is open. Returns true when the key was used up; Enter on a command
    /// that needs nothing more puts its full name in the input and lets the key run it.
    fn on_menu_key(&mut self, key: &KeyEvent) -> bool {
        let items = self.menu();
        if items.is_empty() {
            return false;
        }
        let selected = self.menu_selected.min(items.len() - 1);
        if items[selected].sigil == '@' && matches!(key.code, KeyCode::Tab | KeyCode::Enter) {
            // A path already typed out, such as a folder's, leaves the key to do what it does without the list:
            // Enter sends the message.
            return self.choose_file(&items[selected].name);
        }
        let mut moved = |to: usize| {
            self.menu_selected = to;
            self.menu_first = crate::slash::window(self.menu_first, to, items.len());
        };
        match key.code {
            KeyCode::Up => moved(selected.checked_sub(1).unwrap_or(items.len() - 1)),
            KeyCode::Down => moved((selected + 1) % items.len()),
            KeyCode::Tab => self.set_input(format!("/{} ", items[selected].name)),
            KeyCode::Enter => {
                let item = &items[selected];
                if item.args.is_some() {
                    self.set_input(format!("/{} ", item.name));
                } else {
                    self.set_input(format!("/{}", item.name));
                    return false;
                }
            }
            KeyCode::Esc => self.menu_hidden = true,
            _ => return false,
        }
        true
    }

    /// Puts `text` in the input in place of what was there, labels included.
    fn set_input(&mut self, text: String) {
        self.pastes.clear();
        self.input = text;
        self.cursor = self.input.chars().count();
        self.edited();
    }

    /// The input changed: the command list opens again at its top.
    fn edited(&mut self) {
        self.menu_hidden = false;
        self.menu_selected = 0;
        self.menu_first = 0;
        self.want_files();
    }

    async fn on_key(&mut self, key: KeyEvent) {
        if !self.picker.is_empty() {
            self.on_picker_key(key).await;
            return;
        }
        if self.sub_view.is_some() {
            self.on_view_key(key);
            return;
        }
        if self.job_view.is_some() {
            self.on_job_key(key);
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if !ctrl && self.on_menu_key(&key) {
            return;
        }
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if self.busy {
                    self.stop();
                } else if !self.input.is_empty() {
                    self.clear_input();
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Char('d') if ctrl => {
                if self.input.is_empty() && !self.busy {
                    self.quit = true;
                }
            }
            KeyCode::Char('j') if ctrl => self.insert('\n'),
            KeyCode::Char('v') if ctrl => {
                let tx = self.done_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(Done::Clipboard(crate::images::from_clipboard()));
                });
            }
            KeyCode::Esc => {
                // Only an Esc that did nothing else counts towards the double Esc: pressing it twice to stop a turn
                // or to clear the input must not open the rewind list.
                let now = tokio::time::Instant::now();
                let last = self.last_esc.take();
                if self.busy {
                    self.stop();
                } else if !self.input.is_empty() {
                    self.clear_input();
                } else if last.is_some_and(|t| now - t < DOUBLE_ESC) {
                    self.open_rewind();
                } else {
                    self.last_esc = Some(now);
                }
            }
            KeyCode::Enter => {
                let text = self.input.trim().to_string();
                if text.is_empty() {
                    return;
                }
                if self.going_back {
                    self.error("going back is not done yet; send this once it is");
                    return;
                }
                let text = self.pastes.expand(&text);
                self.clear_input();
                self.history.add(&text);
                if text.starts_with('/') {
                    self.command(&text).await;
                } else if self.busy {
                    self.steer(text);
                } else {
                    self.send_prompt(text);
                }
            }
            KeyCode::Char('o') if ctrl => self.expand_tools = !self.expand_tools,
            KeyCode::Char(c) => self.insert(c),
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    // A paste's label goes whole: a label missing a character would be sent as typed.
                    let end = self.byte_at(self.cursor);
                    let before = &self.input[..end];
                    let label = self.pastes.ending(before).or(self.images.ending(before));
                    let len = label.map_or_else(
                        || {
                            self.input[..end]
                                .chars()
                                .next_back()
                                .map_or(0, char::len_utf8)
                        },
                        str::len,
                    );
                    self.cursor -= self.input[end - len..end].chars().count();
                    self.input.replace_range(end - len..end, "");
                    self.edited();
                }
            }
            KeyCode::Delete => {
                if self.cursor < self.input.chars().count() {
                    let at = self.byte_at(self.cursor);
                    let after = &self.input[at..];
                    let label = self.pastes.starting(after).or(self.images.starting(after));
                    let len = label.map_or_else(
                        || self.input[at..].chars().next().map_or(0, char::len_utf8),
                        str::len,
                    );
                    self.input.replace_range(at..at + len, "");
                    self.edited();
                }
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.input.chars().count()),
            KeyCode::Home if ctrl => self.scroll_up.set(usize::MAX),
            KeyCode::End if ctrl => self.scroll_up.set(0),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.chars().count(),
            KeyCode::PageUp => self.scroll(10),
            KeyCode::PageDown => self.scroll(-10),
            KeyCode::Tab if self.busy => self.queue(),
            KeyCode::BackTab => self.next_mode().await,
            KeyCode::Up => self.up(),
            KeyCode::Down => self.down(),
            _ => {}
        }
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.input
            .char_indices()
            .nth(chars)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len())
    }

    fn insert(&mut self, c: char) {
        let at = self.byte_at(self.cursor);
        self.input.insert(at, c);
        self.cursor += 1;
        self.edited();
    }

    fn insert_str(&mut self, text: &str) {
        let at = self.byte_at(self.cursor);
        self.input.insert_str(at, text);
        self.cursor += text.chars().count();
        self.edited();
    }

    /// Pasted text: a long one goes in as a label, and pasting it again while its label is there puts the text
    /// itself in the label's place.
    fn paste(&mut self, text: &str) {
        if let Some(path) = crate::images::pasted_file(text) {
            match crate::images::read_file(&path) {
                Ok((mime, data)) => {
                    let label = self.images.add(mime, data);
                    self.insert_str(&label);
                }
                Err(e) => {
                    self.error(format!("{} is not added as a picture: {e}", path.display()));
                    self.insert_str(text);
                }
            }
            return;
        }
        if let Some((label, whole)) = self.pastes.take_same(&self.input, text) {
            let at = self.input.find(&label).unwrap_or_default();
            self.input.replace_range(at..at + label.len(), &whole);
            self.cursor = self.input[..at + whole.len()].chars().count();
            self.edited();
            return;
        }
        match self.pastes.add(text) {
            Some(label) => self.insert_str(&label),
            None => self.insert_str(text),
        }
    }

    fn clear_input(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.pastes.clear();
    }

    fn on_done(&mut self, d: Done) {
        match d {
            Done::Prompt(r) => {
                self.busy = false;
                if let Ok(v) = &r {
                    self.tokens.0 += v["usage"]["inputTokens"].as_u64().unwrap_or(0);
                    self.tokens.1 += v["usage"]["outputTokens"].as_u64().unwrap_or(0);
                    if let Some(r) = v["usage"]["cachedReadTokens"].as_u64() {
                        *self.cache_read.get_or_insert(0) += r;
                    }
                }
                // A turn may have switched branches.
                self.branch = git_branch(std::path::Path::new(&self.cwd));
                if let Some(p) = self.permission.take() {
                    drop(p);
                }
                let stopped = match &r {
                    Ok(v) => v["stopReason"].as_str() == Some("cancelled"),
                    Err(_) => true,
                };
                let sent = self.sent.take();
                if let (Err(e), Some((text, at))) = (&r, sent) {
                    if e.code == INVALID_PARAMS {
                        self.refused(text, at);
                    }
                }
                match r {
                    Ok(v) => match v["stopReason"].as_str() {
                        Some("end_turn") | None => {}
                        Some("cancelled") => self.info("stopped"),
                        Some(other) => self.info(format!("the turn stopped: {other}")),
                    },
                    Err(e) => self.error(error_text(&e)),
                }
                self.after_turn(stopped);
                // A plan proposed and nothing sent after it: ask whether to carry it out.
                if !stopped && !self.busy && self.plan_proposed() {
                    self.offer_plan();
                }
            }
            Done::Steer(text, at, r) => {
                if let Err(e) = r {
                    self.steer_failed(text, at, &e);
                }
            }
            Done::Loaded {
                id,
                r,
                mode_error,
                back,
            } => match r {
                Ok(v) => {
                    self.apply_state(&v);
                    self.info(format!("session {id}"));
                    if let Some(e) = mode_error {
                        self.error(format!("this session is in mode {}, {e}", self.mode));
                    }
                }
                Err(e) => {
                    let why = format!("cannot open {id}: {}", error_text(&e));
                    match back_to(back, &id, self.session.as_deref()) {
                        Some(p) => {
                            self.session = Some(p.id);
                            self.entries = p.entries;
                            self.title = p.title;
                            self.error(format!("{why}; back in the session before"));
                        }
                        None => {
                            if self.session.as_deref() == Some(id.as_str()) {
                                self.session = None;
                            }
                            self.error(why);
                        }
                    }
                }
            },
            Done::Checkpoints(r) => {
                let Some(top) = self
                    .picker
                    .last_mut()
                    .filter(|t| t.kind == crate::picker::Kind::Rewind)
                else {
                    return;
                };
                match r {
                    Ok(v) => top.set_rows(Self::checkpoint_rows(&v)),
                    Err(e) => {
                        top.loading = false;
                        top.note = Some(error_text(&e));
                    }
                }
            }
            Done::History(call, r) => self.history_read(call, r),
            Done::Stopped(r) => {
                if let Err(e) = r {
                    let note = format!("cannot stop it: {}", error_text(&e));
                    self.flash = Some((note, tokio::time::Instant::now() + FLASH));
                }
                self.fetch_jobs();
            }
            Done::Jobs(session, r) => self.jobs_listed(session, r),
            Done::Files(files) => self.files = Some(files),
            Done::Clipboard(clip) => match clip {
                Ok(crate::images::Clip::Picture(png)) => {
                    let label = self.images.add("image/png".into(), png);
                    self.insert_str(&label);
                }
                Ok(crate::images::Clip::Text(text)) => self.paste(&text),
                Ok(crate::images::Clip::Nothing) => self.info("the clipboard holds no picture"),
                Err(e) => self.error(format!("cannot read the clipboard: {e}")),
            },
            Done::Rewound(back, r) => {
                self.going_back = false;
                self.rewound(back, r);
            }
            Done::Listed(all, r) => {
                let rows = r.as_ref().ok().map(|v| self.session_rows(v, all));
                // The answer is for the picker on screen only if it still lists the same sessions.
                let Some(top) = self
                    .picker
                    .last_mut()
                    .filter(|t| t.kind == crate::picker::Kind::Sessions { all })
                else {
                    return;
                };
                match (rows, r) {
                    (Some(rows), _) => top.set_rows(rows),
                    (None, Err(e)) => {
                        top.loading = false;
                        top.note = Some(error_text(&e));
                    }
                    (None, Ok(_)) => top.loading = false,
                }
            }
            Done::Deleted(id, r) => {
                let top = self
                    .picker
                    .last_mut()
                    .filter(|t| matches!(t.kind, crate::picker::Kind::Sessions { .. }));
                match (r, top) {
                    (Ok(_), Some(top)) => {
                        top.rows.retain(|row| row.id != id);
                        let len = top.shown().len();
                        top.selected = top.selected.min(len.saturating_sub(1));
                    }
                    (Ok(_), None) => {}
                    (Err(e), Some(top)) => top.note = Some(error_text(&e)),
                    (Err(e), None) => self.error(error_text(&e)),
                }
            }
            Done::Models(provider, r) => {
                let answer = r.as_ref().ok().map(|v| self.model_rows(v));
                // The list may be under another picker by now (Tab went on to the providers).
                let Some(top) = self
                    .picker
                    .iter_mut()
                    .rev()
                    .find(|t| t.kind == crate::picker::Kind::Model && t.provider == provider)
                else {
                    return;
                };
                top.loading = false;
                top.info = None;
                match (answer, r) {
                    (Some((rows, problems)), _) => {
                        top.replace_rows(rows);
                        if !problems.is_empty() {
                            top.note = Some(problems.join(" · "));
                        }
                    }
                    (None, Err(e)) => top.note = Some(error_text(&e)),
                    (None, Ok(_)) => {}
                }
            }
            Done::Providers(r) => match r {
                Ok(v) => {
                    self.providers = v["providers"].as_array().cloned().unwrap_or_default();
                    if let Some(f) = v["authFile"].as_str() {
                        self.auth_file = Some(f.to_string());
                    }
                    let rows = self.provider_rows();
                    for s in self
                        .picker
                        .iter_mut()
                        .filter(|s| s.kind == crate::picker::Kind::Providers)
                    {
                        if s.loading {
                            s.set_rows(rows.clone());
                        } else {
                            s.replace_rows(rows.clone());
                        }
                    }
                }
                Err(e) => {
                    if let Some(top) = self.picker.last_mut() {
                        top.loading = false;
                        top.note = Some(error_text(&e));
                    }
                }
            },
            Done::LoggedIn(id, r) => {
                let at = self.picker.iter().rposition(|s| {
                    s.kind == crate::picker::Kind::Key && s.provider.as_deref() == Some(id.as_str())
                });
                let Some(at) = at else {
                    // The key field was closed while the key was checked: the answer still counts.
                    let name = self.provider_name(&id);
                    match r {
                        Ok(v) => {
                            let note = v["warning"].as_str().unwrap_or("key checked and saved");
                            self.info(format!("{name}: {note}"));
                        }
                        Err(e) => self.error(format!(
                            "{name}: {}",
                            e.data
                                .as_ref()
                                .and_then(|d| d["details"].as_str())
                                .map_or_else(|| error_text(&e), str::to_string)
                        )),
                    }
                    self.list_providers();
                    return;
                };
                match r {
                    Err(e) => {
                        let s = &mut self.picker[at];
                        s.loading = false;
                        s.info = None;
                        // The agent's own words, without the protocol's name for the error.
                        s.note = Some(
                            e.data
                                .as_ref()
                                .and_then(|d| d["details"].as_str())
                                .map_or_else(|| error_text(&e), str::to_string),
                        );
                    }
                    Ok(v) => {
                        // The key field goes, and the key with it; its provider's models take its place.
                        self.picker.truncate(at);
                        self.list_providers();
                        let mut screen = crate::picker::Screen::new(
                            crate::picker::Kind::Model,
                            format!("Models · {}", self.provider_name(&id)),
                        );
                        screen.provider = Some(id.clone());
                        let wrapped = json!({"providers": [{
                            "name": self.provider_name(&id),
                            "models": v["models"].clone(),
                        }]});
                        screen.set_rows(self.model_rows(&wrapped).0);
                        screen.info = Some(match v["warning"].as_str() {
                            Some(w) => w.to_string(),
                            None => "key checked and saved · choose a model".to_string(),
                        });
                        self.picker.push(screen);
                    }
                }
            }
            Done::LoggedOut(id, r) => {
                match r {
                    Ok(_) => {
                        let name = self.provider_name(&id);
                        if let Some(top) = self.picker.last_mut() {
                            top.info = Some(format!("forgot the key saved for {name}"));
                        }
                    }
                    Err(e) => {
                        if let Some(top) = self.picker.last_mut() {
                            top.note = Some(error_text(&e));
                        }
                    }
                }
                self.list_providers();
            }
        }
    }

    /// Moves the transcript `by` rows, up when positive. Drawing caps it at the top, so a wheel spun past the top
    /// is not owed back before scrolling down moves anything.
    fn scroll(&mut self, by: isize) {
        let at = if self.sub_view.is_some() || self.job_view.is_some() {
            &self.sub_scroll
        } else {
            &self.scroll_up
        };
        at.set(at.get().saturating_add_signed(by));
    }

    /// Keys while a subagent's work is open: ← and → go to the others, ↑ back to the transcript, ↓ to the list of
    /// them, and Esc twice stops this one while it works, once going back when it is done. Ctrl+C goes back too
    /// rather than stopping the turn, which a press meant for this view should not do.
    fn on_view_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(call) = self.sub_view.as_ref().map(|v| v.call.clone()) else {
            return;
        };
        let last_esc = self.last_esc.take();
        match key.code {
            KeyCode::Esc => {
                let now = tokio::time::Instant::now();
                if !self.subagent_runs(&call) {
                    self.sub_view = None;
                } else if last_esc.is_some_and(|t| now - t < FLASH) {
                    self.flash = None;
                    self.stop_subagent(call);
                } else {
                    self.last_esc = Some(now);
                    self.flash = Some(("Esc again stops this subagent".into(), now + FLASH));
                }
            }
            KeyCode::Char('q') | KeyCode::Up => self.sub_view = None,
            KeyCode::Char('c') if ctrl => self.sub_view = None,
            KeyCode::Char('o') if ctrl => self.expand_tools = !self.expand_tools,
            KeyCode::Left | KeyCode::Right => {
                let step = if key.code == KeyCode::Left { -1 } else { 1 };
                if let Some(to) = sibling(&self.entries, &call, step) {
                    self.open_subagent(to);
                }
            }
            KeyCode::Down => self.open_agents(),
            KeyCode::PageUp => self.scroll(10),
            KeyCode::PageDown => self.scroll(-10),
            KeyCode::Home => self.sub_scroll.set(usize::MAX),
            KeyCode::End => self.sub_scroll.set(0),
            _ => {}
        }
    }

    /// Keys while a background command's output is open: ↑, q or Ctrl+C back to the transcript, ↓ to the list of
    /// them, and Esc twice stops it while it runs, once going back when it has ended.
    fn on_job_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(id) = self.job_view.as_ref().map(|v| v.id.clone()) else {
            return;
        };
        let last_esc = self.last_esc.take();
        match key.code {
            KeyCode::Esc => {
                let now = tokio::time::Instant::now();
                if !self.job_runs(&id) {
                    self.job_view = None;
                } else if last_esc.is_some_and(|t| now - t < FLASH) {
                    self.flash = None;
                    self.stop_job(id);
                } else {
                    self.last_esc = Some(now);
                    self.flash = Some(("Esc again stops this command".into(), now + FLASH));
                }
            }
            KeyCode::Char('q') | KeyCode::Up => self.job_view = None,
            KeyCode::Char('c') if ctrl => self.job_view = None,
            KeyCode::Down => self.open_jobs(),
            KeyCode::PageUp => self.scroll(10),
            KeyCode::PageDown => self.scroll(-10),
            KeyCode::Home => self.sub_scroll.set(usize::MAX),
            KeyCode::End => self.sub_scroll.set(0),
            _ => {}
        }
    }

    fn job(&self, id: &str) -> Option<&codezal_protocol::Job> {
        self.jobs.iter().find(|j| j.id == id)
    }

    fn job_runs(&self, id: &str) -> bool {
        self.job(id).is_some_and(|j| j.ended.is_none())
    }

    /// Whether background commands are watched: the turn may start one, one runs, or one's output is open.
    fn watching_jobs(&self) -> bool {
        self.session.is_some()
            && (self.busy || crate::jobs::running(&self.jobs) > 0 || self.job_view.is_some())
    }

    /// Each second while something is watched: the open output is read again, and every other second the
    /// commands are listed again.
    fn on_second(&mut self) {
        if !self.watching_jobs() {
            return;
        }
        self.ticks += 1;
        self.read_job();
        if self.ticks.is_multiple_of(2) {
            self.fetch_jobs();
        }
    }

    /// Asks the agent for the session's background commands, unless a list is on its way.
    fn fetch_jobs(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.jobs_asked {
            return;
        }
        self.jobs_asked = true;
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(method::SESSION_JOBS, json!({"sessionId": session}))
                .await;
            let _ = tx.send(Done::Jobs(session, r));
        });
    }

    fn jobs_listed(&mut self, session: String, r: Result<Value, RpcError>) {
        self.jobs_asked = false;
        if self.session.as_deref() != Some(session.as_str()) {
            // Listed for a session left meanwhile: the one open now is listed instead.
            self.fetch_jobs();
            return;
        }
        // An agent without background commands, or one that failed to list them, shows none.
        self.jobs = r
            .ok()
            .and_then(|v| serde_json::from_value::<codezal_protocol::JobsResult>(v).ok())
            .map(|r| r.jobs)
            .unwrap_or_default();
        self.read_job();
        if let Some(top) = self
            .picker
            .last_mut()
            .filter(|p| p.kind == crate::picker::Kind::Jobs)
        {
            top.update_rows(crate::jobs::rows(&self.jobs));
            top.info = self.jobs.is_empty().then(|| NO_JOBS.into());
        }
    }

    /// The session's background commands, running ones first, to see one's output or stop it.
    fn open_jobs(&mut self) {
        if self.session.is_none() {
            self.error("no session yet");
            return;
        }
        let mut screen =
            crate::picker::Screen::new(crate::picker::Kind::Jobs, "Background commands");
        screen.set_rows(crate::jobs::rows(&self.jobs));
        screen.info = self.jobs.is_empty().then(|| NO_JOBS.into());
        self.picker.push(screen);
        self.fetch_jobs();
    }

    /// Opens background command `id`'s output in place of the transcript.
    fn open_job(&mut self, id: String) {
        self.sub_view = None;
        self.job_view = Some(crate::jobs::JobView {
            id,
            session: self.session.clone(),
            lines: Vec::new(),
            note: Some("nothing yet".into()),
        });
        self.sub_scroll.set(0);
        self.sub_rows.set(0);
        self.read_job();
    }

    /// Reads the open command's output again from its file, which the agent writes on this machine.
    fn read_job(&mut self) {
        let Some(id) = self.job_view.as_ref().map(|v| v.id.clone()) else {
            return;
        };
        let path = self.job(&id).map(|j| j.path.clone());
        let Some(v) = &mut self.job_view else { return };
        let Some(path) = path else {
            if v.lines.is_empty() {
                v.note = Some("reading it…".into());
            }
            return;
        };
        match crate::jobs::tail(std::path::Path::new(&path)) {
            Ok(lines) => {
                v.note = lines.is_empty().then(|| "nothing yet".into());
                v.lines = lines;
            }
            Err(e) => v.note = Some(format!("cannot read {path}: {e}")),
        }
    }

    /// Asks the agent to stop background command `id` and what it started.
    fn stop_job(&mut self, id: String) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_STOP_JOB,
                    json!({"sessionId": session, "id": id}),
                )
                .await;
            let _ = tx.send(Done::Stopped(r));
        });
    }

    /// Whether the subagent of `call` still works or waits to start, and so can be stopped.
    fn subagent_runs(&self, call: &str) -> bool {
        self.entries.iter().any(|e| {
            matches!(e, Entry::Tool { id, subagent: true, status: ToolCallStatus::Pending | ToolCallStatus::InProgress, .. } if id == call)
        })
    }

    /// Asks the agent to stop the subagent of `call`; the turn and the other subagents go on, and its row ends as
    /// cancelled once the agent says so.
    fn stop_subagent(&mut self, call: String) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_STOP_SUBAGENT,
                    json!({"sessionId": session, "toolCallId": call}),
                )
                .await;
            let _ = tx.send(Done::Stopped(r));
        });
    }

    /// Opens the work of the subagent that `call` ran, in place of the transcript.
    fn open_subagent(&mut self, call: String) {
        let Some(Entry::Tool { title, .. }) = self
            .entries
            .iter()
            .find(|e| e.is_subagent() && matches!(e, Entry::Tool { id, .. } if *id == call))
        else {
            return;
        };
        self.job_view = None;
        self.sub_view = Some(SubView {
            call,
            session: self.session.clone(),
            title: title.clone(),
            entries: Vec::new(),
            note: Some("reading its work…".into()),
            fetching: false,
            again: false,
        });
        *self.sub_cache.borrow_mut() = Default::default();
        self.sub_scroll.set(0);
        self.sub_rows.set(0);
        self.fetch_subagent();
    }

    /// Reads the open subagent's work from the agent; while a read is on its way, one more is asked for after it.
    fn fetch_subagent(&mut self) {
        let Some(v) = &self.sub_view else { return };
        let (child, finished) = self
            .entries
            .iter()
            .find_map(|e| match e {
                Entry::Tool {
                    id,
                    sub_session,
                    status,
                    ..
                } if *id == v.call => Some((
                    sub_session.clone(),
                    matches!(status, ToolCallStatus::Completed | ToolCallStatus::Failed),
                )),
                _ => None,
            })
            .unwrap_or((None, true));
        let session = self.session.clone();
        let Some(v) = &mut self.sub_view else { return };
        if v.fetching {
            v.again = true;
            return;
        }
        let (Some(child), Some(session)) = (child, session) else {
            // The agent names the subagent's session as it starts it; one that ended unnamed, as when it could not
            // start, left nothing to read.
            if v.entries.is_empty() {
                v.note = Some(if finished {
                    "it kept no record of its work".into()
                } else {
                    "starting…".into()
                });
            }
            return;
        };
        v.fetching = true;
        let (client, tx, call) = (self.client.clone(), self.done_tx.clone(), v.call.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_HISTORY,
                    json!({"sessionId": session, "subagentId": child}),
                )
                .await;
            let _ = tx.send(Done::History(call, r));
        });
    }

    /// Whether a subagent is working, whose row shows how long it has.
    fn subagent_working(&self) -> bool {
        self.entries.iter().rev().any(|e| {
            matches!(
                e,
                Entry::Tool {
                    subagent: true,
                    status: ToolCallStatus::InProgress,
                    ..
                }
            )
        })
    }

    /// Reads the open subagent's work again if it is `call`'s, which just went on.
    fn subagent_went_on(&mut self, call: &str) {
        if self.sub_view.as_ref().is_some_and(|v| v.call == call) {
            self.fetch_subagent();
        }
    }

    /// Closes the subagent's work once its call is gone from the transcript, as after /new, /clear, opening
    /// another session or going back.
    fn tidy_view(&mut self) {
        if self.jobs_of != self.session {
            self.jobs.clear();
            self.jobs_of = self.session.clone();
            self.fetch_jobs();
        }
        if self
            .job_view
            .as_ref()
            .is_some_and(|v| v.session != self.session)
        {
            self.job_view = None;
        }
        let Some(v) = &self.sub_view else { return };
        let there = self
            .entries
            .iter()
            .any(|e| matches!(e, Entry::Tool { id, .. } if *id == v.call));
        if v.session != self.session || !there {
            self.sub_view = None;
        }
    }

    fn history_read(&mut self, call: String, r: Result<Value, RpcError>) {
        let Some(v) = self.sub_view.as_mut().filter(|v| v.call == call) else {
            return;
        };
        v.fetching = false;
        match r.map(|mut v| serde_json::from_value::<Vec<SessionUpdate>>(v["updates"].take())) {
            Ok(Ok(updates)) => {
                v.entries = entries_from(updates);
                v.note = v.entries.is_empty().then(|| "nothing yet".into());
            }
            Ok(Err(e)) => v.note = Some(format!("cannot read its work: {e}")),
            Err(e) => v.note = Some(format!("cannot read its work: {}", error_text(&e))),
        }
        if std::mem::take(&mut v.again) {
            self.fetch_subagent();
        }
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .rev()
            .find(|e| matches!(e, Entry::Tool { id: i, .. } if i == id))
    }

    /// Adds answer text. During a turn it waits to be let out frame by frame; a replayed session is drawn at once.
    fn agent_text(&mut self, text: String) {
        if let Some(p) = &mut self.pending {
            if p.entry + 1 == self.entries.len() {
                p.push(&text);
                return;
            }
        }
        self.flush_pending();
        if !matches!(self.entries.last(), Some(Entry::Agent(_))) {
            self.entries.push(Entry::Agent(String::new()));
        }
        let entry = self.entries.len() - 1;
        if self.busy {
            self.pending = Some(Pending::new(entry, text));
        } else if let Some(Entry::Agent(s)) = self.entries.get_mut(entry) {
            s.push_str(&text);
        }
    }

    fn show_pending(&mut self) {
        let Some(p) = &mut self.pending else {
            return;
        };
        let text = p.next_frame();
        let entry = p.entry;
        if p.is_empty() {
            self.pending = None;
        }
        if let Some(Entry::Agent(s)) = self.entries.get_mut(entry) {
            s.push_str(&text);
        }
    }

    /// Draws all waiting text, so it stays ahead of what comes after it (a tool call, a thought).
    fn flush_pending(&mut self) {
        if let Some(p) = self.pending.take() {
            let entry = p.entry;
            if let Some(Entry::Agent(s)) = self.entries.get_mut(entry) {
                s.push_str(&p.rest());
            }
        }
    }

    fn on_agent(&mut self, ev: Event) {
        let answer_text = matches!(&ev, Event::Update(n) if matches!(
            n.update,
            SessionUpdate::AgentMessageChunk { content: ContentBlock::Text { .. }, .. }
        ));
        if !answer_text {
            self.flush_pending();
        }
        match ev {
            Event::Closed => {
                self.busy = false;
                self.agent_gone = true;
            }
            Event::Permission { request, reply } => {
                if Some(&request.session_id) == self.session.as_ref() {
                    self.permission = Some(Permission { request, reply });
                } else {
                    drop(reply);
                }
            }
            Event::Update(n) => {
                if Some(&n.session_id) != self.session.as_ref() {
                    return;
                }
                match n.update {
                    SessionUpdate::AgentMessageChunk {
                        content: ContentBlock::Text { text },
                        ..
                    } => self.agent_text(text),
                    SessionUpdate::AgentThoughtChunk {
                        content: ContentBlock::Text { text },
                        ..
                    } => {
                        if let Some(Entry::Thought(s)) = self.entries.last_mut() {
                            s.push_str(&text);
                        } else {
                            self.entries.push(Entry::Thought(text));
                        }
                    }
                    SessionUpdate::UserMessageChunk {
                        content: ContentBlock::Text { text },
                        ..
                    } => {
                        self.entries.push(Entry::User(text));
                    }
                    SessionUpdate::ToolCall(t) if parent_call(t.meta.as_ref()).is_some() => {
                        let parent = parent_call(t.meta.as_ref()).unwrap_or_default();
                        if let Some(Entry::Tool { children, .. }) = self.tool_mut(&parent) {
                            children.push(SubCall {
                                id: t.tool_call_id,
                                title: t.title,
                                status: t.status.unwrap_or(ToolCallStatus::Pending),
                            });
                        }
                        self.subagent_went_on(&parent);
                    }
                    SessionUpdate::ToolCallUpdate(u) if parent_call(u.meta.as_ref()).is_some() => {
                        let parent = parent_call(u.meta.as_ref()).unwrap_or_default();
                        if let Some(Entry::Tool { children, .. }) = self.tool_mut(&parent) {
                            if let Some(c) = children.iter_mut().find(|c| c.id == u.tool_call_id) {
                                if let Some(s) = u.status {
                                    c.status = s;
                                }
                                if let Some(t) = u.title {
                                    c.title = t;
                                }
                            }
                        }
                        self.subagent_went_on(&parent);
                    }
                    SessionUpdate::ToolCall(t) => {
                        if self.busy {
                            self.tool_started
                                .insert(t.tool_call_id.clone(), Instant::now());
                        }
                        let (subagent, sub_session) = subagent_meta(t.meta.as_ref());
                        self.entries.push(Entry::Tool {
                            id: t.tool_call_id,
                            detail: tool_detail(t.kind, t.raw_input.as_ref()),
                            kind: t.kind,
                            title: t.title,
                            status: t.status.unwrap_or(ToolCallStatus::Pending),
                            output: String::new(),
                            took: None,
                            children: Vec::new(),
                            subagent,
                            sub_session,
                            started: None,
                        })
                    }
                    SessionUpdate::ToolCallUpdate(u) => {
                        let text = update_text(&u);
                        let (_, named) = subagent_meta(u.meta.as_ref());
                        let finished = matches!(
                            u.status,
                            Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
                        );
                        let started = if finished {
                            self.tool_started.remove(&u.tool_call_id)
                        } else {
                            None
                        };
                        if let Some(Entry::Tool {
                            title,
                            status,
                            output,
                            took,
                            sub_session,
                            subagent,
                            started: began,
                            ..
                        }) = self.tool_mut(&u.tool_call_id)
                        {
                            if named.is_some() {
                                *sub_session = named;
                            }
                            if *subagent
                                && u.status == Some(ToolCallStatus::InProgress)
                                && began.is_none()
                            {
                                *began = Some(Instant::now());
                            }
                            if let Some(s) = u.status {
                                *status = s;
                            }
                            // A subagent's time is counted from when it started, not from when it was called.
                            if let Some(t) = began.filter(|_| finished).or(started) {
                                *took = Some(t.elapsed());
                            }
                            if let Some(t) = u.title {
                                *title = t;
                            }
                            if let Some(t) = text {
                                *output = t;
                            }
                        }
                        self.subagent_went_on(&u.tool_call_id);
                    }
                    SessionUpdate::Plan { entries } => {
                        if let Some(Entry::Plan(p)) = self.entries.last_mut() {
                            *p = entries;
                        } else {
                            self.entries.push(Entry::Plan(entries));
                        }
                    }
                    SessionUpdate::CurrentModeUpdate { current_mode_id } => {
                        self.mode = current_mode_id
                    }
                    SessionUpdate::SessionInfoUpdate { title: Some(t), .. } => self.title = Some(t),
                    SessionUpdate::UsageUpdate { used, size } => self.context = Some((used, size)),
                    SessionUpdate::AvailableCommandsUpdate { available_commands } => {
                        self.commands = available_commands
                            .iter()
                            .filter_map(|c| {
                                let name = c.get("name")?.as_str()?.to_string();
                                let description = c
                                    .get("description")
                                    .and_then(|d| d.as_str())
                                    .unwrap_or_default()
                                    .to_string();
                                Some((name, description))
                            })
                            .collect();
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The answer for the option of this kind. A key for an option the agent did not offer (no "always" for a
/// command it cannot remember) gives none, rather than turning into a refusal; declining always answers.
fn permission_answer(options: &[PermissionOption], kind: &str) -> Option<PermissionOutcome> {
    match options.iter().find(|o| o.kind == kind) {
        Some(o) => Some(PermissionOutcome::Selected {
            option_id: o.option_id.clone(),
        }),
        None if kind == "reject_once" => Some(PermissionOutcome::Cancelled),
        None => None,
    }
}

/// Exposed for the view.
impl Permission {
    pub fn title(&self) -> String {
        let call = &self.request.tool_call;
        let title = call
            .title
            .clone()
            .unwrap_or_else(|| call.tool_call_id.clone());
        // A subagent's question: say so, since its call is not on screen as a call of its own.
        if parent_call(call.meta.as_ref()).is_some() {
            format!("{title} (subagent)")
        } else {
            title
        }
    }

    pub fn option(&self, kind: &str) -> Option<&PermissionOption> {
        self.request.options.iter().find(|o| o.kind == kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_session_keeps_the_mode_chosen_before() {
        assert_eq!(mode_to_keep("ask", "full-access"), Some("ask"));
        // Already in it, or nothing chosen yet (the first session): nothing to switch.
        assert_eq!(mode_to_keep("ask", "ask"), None);
        assert_eq!(mode_to_keep("", "full-access"), None);
    }

    #[test]
    fn the_session_left_is_closed_and_never_the_one_opened() {
        assert_eq!(
            session_left(Some("old".into()), Some("new")),
            Some("old".into())
        );
        assert_eq!(session_left(None, Some("new")), None);
        assert_eq!(session_left(Some("same".into()), Some("same")), None);
    }

    #[test]
    fn a_subagents_work_reads_as_a_transcript_of_its_own() {
        let updates: Vec<SessionUpdate> = serde_json::from_value(json!([
            {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "find it"}},
            {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "where"}},
            {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Looking"}},
            {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": " now."}},
            {"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "ls", "kind": "execute",
             "status": "pending", "rawInput": {"command": "ls"}},
            {"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
             "content": [{"type": "content", "content": {"type": "text", "text": "a\nb"}}]},
            {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Found."}}
        ]))
        .unwrap();
        let entries = entries_from(updates);
        assert_eq!(entries.len(), 5, "{entries:?}");
        assert_eq!(entries[0], Entry::User("find it".into()));
        assert_eq!(entries[1], Entry::Thought("where".into()));
        assert_eq!(entries[2], Entry::Agent("Looking now.".into()));
        assert!(matches!(
            &entries[3],
            Entry::Tool { title, status: ToolCallStatus::Completed, output, subagent: false, .. }
                if title == "ls" && output == "a\nb"
        ));
        assert_eq!(entries[4], Entry::Agent("Found.".into()));
    }

    #[test]
    fn the_agent_marks_a_subagents_call_and_names_its_session() {
        assert_eq!(subagent_meta(None), (false, None));
        assert_eq!(
            subagent_meta(Some(&json!({"codezal": {"parentToolCallId": "p"}}))),
            (false, None)
        );
        assert_eq!(
            subagent_meta(Some(&json!({"codezal": {"subagent": true}}))),
            (true, None)
        );
        assert_eq!(
            subagent_meta(Some(
                &json!({"codezal": {"subagent": true, "subagentSessionId": "kid"}})
            )),
            (true, Some("kid".into()))
        );
    }

    /// A `subagent` call of the transcript that made `calls` calls of its own.
    fn sub(id: &str, status: ToolCallStatus, calls: usize) -> Entry {
        Entry::Tool {
            id: id.into(),
            title: format!("explore · {id}"),
            kind: None,
            detail: String::new(),
            status,
            output: String::new(),
            took: None,
            children: (0..calls)
                .map(|i| SubCall {
                    id: format!("{id}{i}"),
                    title: "Read".into(),
                    status: ToolCallStatus::Completed,
                })
                .collect(),
            subagent: true,
            sub_session: None,
            started: None,
        }
    }

    #[test]
    fn arrows_go_round_the_subagents_in_their_order() {
        let mut plain = sub("bash", ToolCallStatus::Completed, 0);
        if let Entry::Tool { subagent, .. } = &mut plain {
            *subagent = false;
        }
        let entries = vec![
            sub("a", ToolCallStatus::Completed, 0),
            plain,
            sub("b", ToolCallStatus::InProgress, 0),
            sub("c", ToolCallStatus::Pending, 0),
        ];
        assert_eq!(sibling(&entries, "a", 1).as_deref(), Some("b"));
        assert_eq!(sibling(&entries, "b", -1).as_deref(), Some("a"));
        assert_eq!(sibling(&entries, "c", 1).as_deref(), Some("a"));
        assert_eq!(sibling(&entries, "a", -1).as_deref(), Some("c"));
        // Not a subagent, or the only one: nowhere to go.
        assert_eq!(sibling(&entries, "bash", 1), None);
        assert_eq!(sibling(&entries[..1], "a", 1), None);
    }

    #[test]
    fn the_subagent_list_holds_subagents_only_the_latest_first() {
        let mut plain = sub("bash", ToolCallStatus::Completed, 0);
        if let Entry::Tool { subagent, .. } = &mut plain {
            *subagent = false;
        }
        let entries = vec![
            sub("a", ToolCallStatus::Completed, 1),
            plain,
            sub("b", ToolCallStatus::InProgress, 3),
            sub("c", ToolCallStatus::Failed, 0),
        ];
        let rows: Vec<_> = agent_rows(&entries)
            .into_iter()
            .map(|r| (r.id, r.detail))
            .collect();
        assert_eq!(
            rows,
            [
                ("c".to_string(), "failed".to_string()),
                ("b".to_string(), "working · 3 calls".to_string()),
                ("a".to_string(), "done · 1 call".to_string()),
            ]
        );
    }

    #[test]
    fn a_session_that_does_not_open_goes_back_to_the_one_before() {
        let before = || {
            Some(Previous {
                id: "old".into(),
                entries: vec![Entry::Banner, Entry::User("hi".into())],
                title: Some("Old".into()),
            })
        };
        let p = back_to(before(), "new", Some("new")).unwrap();
        assert_eq!(p.id, "old");
        assert_eq!(p.entries.len(), 2);
        assert_eq!(p.title.as_deref(), Some("Old"));
        // Another session was chosen while this one was opening: that one stays.
        assert!(back_to(before(), "new", Some("other")).is_none());
        // Nothing to go back to: the first session at start, or the same one opened again.
        assert!(back_to(None, "new", Some("new")).is_none());
    }

    #[test]
    fn the_mode_list_marks_and_chooses_the_mode_on() {
        let modes = modes_from(&json!({
            "modes": {
                "currentModeId": "ask",
                "availableModes": [
                    {"id": "full-access", "name": "Full access", "description": "Run tools without asking"},
                    {"id": "ask", "name": "Ask"}
                ]
            }
        }))
        .unwrap();
        let rows = mode_rows(&modes, "ask");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "Full access");
        assert_eq!(rows[0].detail, "Run tools without asking");
        assert!(!rows[0].current);
        assert!(rows[1].current);
        assert_eq!(rows[1].detail, "");
        let mut screen = crate::picker::Screen::new(crate::picker::Kind::Mode, "Mode");
        screen.set_rows(rows);
        assert_eq!(screen.selected_row().unwrap().id, "ask");
        // A mode without a name shows its id; a state that lists no modes leaves the known ones as they are.
        let plan = modes_from(&json!({"modes": {"availableModes": [{"id": "plan"}]}})).unwrap();
        assert_eq!(plan[0].1, "plan");
        assert!(modes_from(&json!({"modes": {"currentModeId": "ask"}})).is_none());
    }

    #[test]
    fn help_lists_keys_then_commands_in_aligned_columns() {
        // A description of several lines keeps only its first.
        let agent = vec![(
            "skill:deploy".to_string(),
            "ship it\nUse this skill whenever a release is due.".to_string(),
        )];
        let text = help_text(&agent);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "keys");
        let commands = lines.iter().position(|l| *l == "commands").unwrap();
        assert_eq!(commands, KEYS.len() + 1);
        assert!(text.contains("/mode "));
        assert!(lines.last().unwrap().starts_with("  /skill:deploy"));
        assert!(lines.last().unwrap().ends_with("  ship it"));
        // Within a section every description starts in the same column, counted in characters.
        let column = |line: &str, description: &str| {
            line[..line.rfind(description).unwrap()].chars().count()
        };
        let keys: Vec<usize> = lines[1..commands]
            .iter()
            .zip(KEYS)
            .map(|(l, (_, d))| column(l, d))
            .collect();
        assert!(keys.iter().all(|c| *c == keys[0]), "{keys:?}");
        let descriptions = crate::slash::BUILT_IN
            .iter()
            .map(|(_, _, d)| *d)
            .chain(["ship it"]);
        let cmds: Vec<usize> = lines[commands + 1..]
            .iter()
            .zip(descriptions)
            .map(|(l, d)| column(l, d))
            .collect();
        assert!(cmds.iter().all(|c| *c == cmds[0]), "{cmds:?}");
    }

    fn option(id: &str, kind: &str) -> PermissionOption {
        PermissionOption {
            option_id: id.into(),
            name: id.into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn arrows_move_between_the_lines_of_a_message() {
        let text = "çok uzun\nab\nşey";
        // From column 5 of the first line down: the short second line's end, then column 2 of the third.
        assert_eq!(line_below(text, 5), Some(11));
        assert_eq!(line_below(text, 11), Some(14));
        assert_eq!(line_below(text, 14), None, "the last line");
        assert_eq!(line_above(text, 14), Some(11));
        assert_eq!(line_above(text, 11), Some(2));
        assert_eq!(line_above(text, 2), None, "the first line");
        assert_eq!(line_above("one line", 3), None);
        assert_eq!(line_below("one line", 3), None);
    }

    #[test]
    fn a_key_for_an_option_not_offered_does_nothing() {
        let without_always = [
            option("allow", "allow_once"),
            option("reject", "reject_once"),
        ];
        assert_eq!(permission_answer(&without_always, "allow_always"), None);
        assert_eq!(
            permission_answer(&without_always, "allow_once"),
            Some(PermissionOutcome::Selected {
                option_id: "allow".into()
            })
        );
        let only_allow = [option("allow", "allow_once")];
        assert_eq!(
            permission_answer(&only_allow, "reject_once"),
            Some(PermissionOutcome::Cancelled)
        );
    }
}
