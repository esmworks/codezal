//! State and input handling.

use std::sync::Arc;

use anyhow::Result;
use codezal_client::{AcpClient, Event};
use codezal_protocol::{
    method, ContentBlock, PermissionOutcome, PlanEntry, RequestPermissionRequest,
    RequestPermissionResponse, RpcError, SessionUpdate, ToolCallContent, ToolCallStatus,
};
use ratatui::crossterm::event::{
    self, Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use crate::stream::{Pending, FRAME};

/// Shortest time between two frames: about 60 a second.
const MIN_FRAME: std::time::Duration = std::time::Duration::from_millis(16);
use crate::Options;

#[derive(Clone, PartialEq)]
pub enum Entry {
    User(String),
    Agent(String),
    Thought(String),
    Tool {
        id: String,
        title: String,
        status: ToolCallStatus,
        output: String,
    },
    Plan(Vec<PlanEntry>),
    Info(String),
    Error(String),
}

pub struct Permission {
    pub request: RequestPermissionRequest,
    reply: oneshot::Sender<RequestPermissionResponse>,
}

/// Results of requests that run in the background.
enum Done {
    Prompt(Result<Value, RpcError>),
    Steer(Result<Value, RpcError>),
    Loaded(String, Result<Value, RpcError>),
    Listed(Result<Value, RpcError>),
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
    pub input: String,
    /// Cursor position in `input`, in chars.
    pub cursor: usize,
    pub busy: bool,
    pub permission: Option<Permission>,
    /// Lines scrolled up from the bottom of the transcript.
    pub scroll_up: u16,
    pub mode: String,
    pub model: String,
    pub context: Option<(u64, u64)>,
    listed: Vec<String>,
    quit: bool,
    /// Set when the agent's output ended; the UI then exits and says where the agent's log is.
    agent_gone: bool,
    done_tx: mpsc::UnboundedSender<Done>,
}

const HELP: &str = "Enter send · Ctrl+J new line · Enter during a turn adds to it · Esc stop · PgUp/PgDn scroll\n\
/new  new session · /sessions  list sessions · /load <n|id>  open one · /mode ask|full-access · /model <name> · /quit";

pub async fn run(opts: Options) -> Result<()> {
    let (client, mut events) = AcpClient::spawn(&opts.exe, &["acp"], Some(&opts.log)).await?;
    client
        .initialize()
        .await
        .map_err(|e| anyhow::anyhow!("the agent did not start: {e}"))?;
    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    let mut app = App {
        client: client.clone(),
        cwd: opts.cwd.display().to_string(),
        session: None,
        title: None,
        entries: vec![Entry::Info(format!(
            "codezal {} · {}",
            env!("CARGO_PKG_VERSION"),
            HELP
        ))],
        pending: None,
        draw_cache: Default::default(),
        input: String::new(),
        cursor: 0,
        busy: false,
        permission: None,
        scroll_up: 0,
        mode: String::new(),
        model: opts.model.clone().unwrap_or_default(),
        context: None,
        commands: Vec::new(),
        listed: Vec::new(),
        quit: false,
        agent_gone: false,
        done_tx,
    };
    match &opts.resume {
        Some(id) => app.load(id.clone()),
        None => app.new_session().await,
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
    let mut terminal = ratatui::init();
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
            }
            let wake = due.unwrap_or_else(tokio::time::Instant::now);
            tokio::select! {
                Some(ev) = keys.recv() => {
                    app.on_term(ev).await;
                    urgent = true;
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
                _ = tokio::time::sleep_until(wake), if dirty => continue,
            }
            dirty = true;
            if app.quit || app.agent_gone {
                break;
            }
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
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
        if let Some(opts) = v.get("configOptions").and_then(Value::as_array) {
            for o in opts {
                if o.get("id").and_then(Value::as_str) == Some("model") {
                    if let Some(m) = o.get("currentValue").and_then(Value::as_str) {
                        self.model = m.into();
                    }
                }
            }
        }
    }

    async fn new_session(&mut self) {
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
                self.apply_state(&v);
                if !wanted.is_empty() && wanted != self.model {
                    self.set_model(wanted).await;
                }
            }
            Err(e) => self.error(format!("cannot start a session: {}", error_text(&e))),
        }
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
                self.info(format!("model: {}", self.model));
            }
            Err(e) => self.error(error_text(&e)),
        }
    }

    fn load(&mut self, id: String) {
        self.entries.clear();
        self.pending = None;
        self.session = Some(id.clone());
        self.title = None;
        self.scroll_up = 0;
        let (client, tx, cwd) = (self.client.clone(), self.done_tx.clone(), self.cwd.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_LOAD,
                    json!({"sessionId": id, "cwd": cwd, "mcpServers": []}),
                )
                .await;
            let _ = tx.send(Done::Loaded(id, r));
        });
    }

    fn send_prompt(&mut self, text: String) {
        let Some(sid) = self.session.clone() else {
            self.error("no session; use /new");
            return;
        };
        self.entries.push(Entry::User(text.clone()));
        self.busy = true;
        self.scroll_up = 0;
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_PROMPT,
                    json!({"sessionId": sid, "prompt": [ContentBlock::text(text)]}),
                )
                .await;
            let _ = tx.send(Done::Prompt(r));
        });
    }

    fn steer(&mut self, text: String) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        self.entries.push(Entry::User(text.clone()));
        self.scroll_up = 0;
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_STEERING,
                    json!({"sessionId": sid, "prompt": [ContentBlock::text(text)]}),
                )
                .await;
            let _ = tx.send(Done::Steer(r));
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
        if self.busy && !matches!(cmd, "/help" | "/quit" | "/exit") {
            self.error("a turn is running; stop it with Esc first");
            return;
        }
        match cmd {
            "/help" => {
                let mut text = HELP.to_string();
                for (name, description) in &self.commands {
                    text.push_str(&format!("\n/{name}  {description}"));
                }
                self.info(text);
            }
            "/quit" | "/exit" => self.quit = true,
            "/new" => {
                self.entries.clear();
                self.pending = None;
                self.new_session().await;
                self.info("new session");
            }
            "/sessions" => {
                let (client, tx, cwd) =
                    (self.client.clone(), self.done_tx.clone(), self.cwd.clone());
                tokio::spawn(async move {
                    let r = client
                        .request(method::SESSION_LIST, json!({"cwd": cwd}))
                        .await;
                    let _ = tx.send(Done::Listed(r));
                });
            }
            "/load" | "/resume" => {
                let id = match arg.parse::<usize>() {
                    Ok(n) if n >= 1 && n <= self.listed.len() => self.listed[n - 1].clone(),
                    _ if !arg.is_empty() => arg,
                    _ => {
                        self.error("usage: /load <number from /sessions or session id>");
                        return;
                    }
                };
                self.load(id);
            }
            "/mode" => {
                let Some(sid) = self.session.clone() else {
                    return;
                };
                match self
                    .client
                    .request(
                        method::SESSION_SET_MODE,
                        json!({"sessionId": sid, "modeId": arg}),
                    )
                    .await
                {
                    Ok(_) => {
                        self.mode = arg;
                        self.info(format!("mode: {}", self.mode));
                    }
                    Err(e) => self.error(error_text(&e)),
                }
            }
            "/model" => {
                if arg.is_empty() {
                    self.info(format!("model: {}", self.model));
                } else {
                    self.set_model(arg).await;
                }
            }
            _ => self.error(format!("unknown command {cmd}; /help lists them")),
        }
    }

    fn answer_permission(&mut self, kind: &str) {
        let Some(p) = self.permission.take() else {
            return;
        };
        let option = p
            .request
            .options
            .iter()
            .find(|o| o.kind == kind)
            .map(|o| o.option_id.clone());
        let outcome = match option {
            Some(option_id) => PermissionOutcome::Selected { option_id },
            None => PermissionOutcome::Cancelled,
        };
        let _ = p.reply.send(RequestPermissionResponse { outcome });
    }

    async fn on_term(&mut self, ev: TermEvent) {
        let TermEvent::Key(key) = ev else { return };
        if key.kind != KeyEventKind::Press {
            return;
        }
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

    fn stop(&mut self) {
        if let (true, Some(s)) = (self.busy, &self.session) {
            self.client.cancel(s);
        }
    }

    async fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if self.busy {
                    self.stop();
                } else if !self.input.is_empty() {
                    self.input.clear();
                    self.cursor = 0;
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
            KeyCode::Esc => {
                if self.busy {
                    self.stop();
                } else {
                    self.input.clear();
                    self.cursor = 0;
                }
            }
            KeyCode::Enter => {
                let text = self.input.trim().to_string();
                if text.is_empty() {
                    return;
                }
                self.input.clear();
                self.cursor = 0;
                if text.starts_with('/') {
                    self.command(&text).await;
                } else if self.busy {
                    self.steer(text);
                } else {
                    self.send_prompt(text);
                }
            }
            KeyCode::Char(c) => self.insert(c),
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    let at = self.byte_at(self.cursor - 1);
                    self.input.remove(at);
                    self.cursor -= 1;
                }
            }
            KeyCode::Delete => {
                if self.cursor < self.input.chars().count() {
                    let at = self.byte_at(self.cursor);
                    self.input.remove(at);
                }
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.input.chars().count()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.chars().count(),
            KeyCode::PageUp => self.scroll_up = self.scroll_up.saturating_add(10),
            KeyCode::PageDown => self.scroll_up = self.scroll_up.saturating_sub(10),
            KeyCode::Up => self.scroll_up = self.scroll_up.saturating_add(1),
            KeyCode::Down => self.scroll_up = self.scroll_up.saturating_sub(1),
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
    }

    fn on_done(&mut self, d: Done) {
        match d {
            Done::Prompt(r) => {
                self.busy = false;
                if let Some(p) = self.permission.take() {
                    drop(p);
                }
                match r {
                    Ok(v) => match v["stopReason"].as_str() {
                        Some("end_turn") | None => {}
                        Some("cancelled") => self.info("stopped"),
                        Some(other) => self.info(format!("the turn stopped: {other}")),
                    },
                    Err(e) => self.error(error_text(&e)),
                }
            }
            Done::Steer(r) => {
                if let Err(e) = r {
                    self.error(format!("not added to the turn: {}", error_text(&e)));
                }
            }
            Done::Loaded(id, r) => match r {
                Ok(v) => {
                    self.apply_state(&v);
                    self.info(format!("session {id}"));
                }
                Err(e) => {
                    self.session = None;
                    self.error(format!("cannot open {id}: {}", error_text(&e)));
                }
            },
            Done::Listed(r) => match r {
                Ok(v) => {
                    self.listed.clear();
                    let mut lines =
                        vec!["sessions in this folder (open with /load <n>):".to_string()];
                    for (i, s) in v["sessions"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .take(30)
                        .enumerate()
                    {
                        let id = s["sessionId"].as_str().unwrap_or_default().to_string();
                        let title = s["title"].as_str().unwrap_or("(untitled)");
                        let when = s["updatedAt"]
                            .as_str()
                            .unwrap_or_default()
                            .get(..16)
                            .unwrap_or_default()
                            .replace('T', " ");
                        lines.push(format!("{:>3}. {when}  {title}", i + 1));
                        self.listed.push(id);
                    }
                    if self.listed.is_empty() {
                        lines.push("  none yet".into());
                    }
                    self.info(lines.join("\n"));
                }
                Err(e) => self.error(error_text(&e)),
            },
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
                    SessionUpdate::ToolCall(t) => self.entries.push(Entry::Tool {
                        id: t.tool_call_id,
                        title: t.title,
                        status: t.status.unwrap_or(ToolCallStatus::Pending),
                        output: String::new(),
                    }),
                    SessionUpdate::ToolCallUpdate(u) => {
                        let text: Option<String> = u.content.as_ref().map(|c| {
                            c.iter()
                                .filter_map(|c| match c {
                                    ToolCallContent::Content {
                                        content: ContentBlock::Text { text },
                                    } => Some(text.clone()),
                                    ToolCallContent::Diff { path, .. } => {
                                        Some(format!("changed {path}"))
                                    }
                                    _ => None,
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        });
                        if let Some(Entry::Tool {
                            title,
                            status,
                            output,
                            ..
                        }) = self.tool_mut(&u.tool_call_id)
                        {
                            if let Some(s) = u.status {
                                *status = s;
                            }
                            if let Some(t) = u.title {
                                *title = t;
                            }
                            if let Some(t) = text {
                                *output = t;
                            }
                        }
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

/// Exposed for the view.
impl Permission {
    pub fn title(&self) -> String {
        self.request
            .tool_call
            .title
            .clone()
            .unwrap_or_else(|| self.request.tool_call.tool_call_id.clone())
    }
}
