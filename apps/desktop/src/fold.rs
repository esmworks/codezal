//! ACP session updates folded into the transcript the timeline draws.
//!
//! ACP has no update that starts or ends a turn: a turn runs while its `session/prompt` request is unanswered, and
//! a history replayed by `session/load` is a run of chunks with no message ids. So the person's words open a new
//! exchange, the agent's first output after them opens the reply it goes to, and the app says when a turn or a
//! replay is over. Times come in from outside, so the fold can be tried with fixed ones.
//!
//! A replayed history says neither when its messages were sent nor which model wrote each reply, so its messages
//! carry no times and its replies no model: the footer under a reply then shows no made-up duration. Replies run in
//! the window carry the model the chat had when the message went.

use std::collections::{HashMap, HashSet};

use codezal_protocol::{
    ContentBlock, SessionUpdate, ToolCallContent, ToolCallStatus, ToolCallUpdate, ToolKind,
};
use opencode_kit::model::{
    Assistant, Attachment, Message, ModelRef, Notice, NoticeKind, Part, ToolStatus, Transcript,
    set_user_created, set_user_files, user_files,
};
use serde_json::{Value, json};

/// How a turn ended, as the app learnt it from the prompt's answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Ended {
    Done,
    Stopped,
    Failed(String),
}

pub struct Fold {
    pub transcript: Transcript,
    /// The reply the agent's output goes to, by its place in the messages.
    open: Option<usize>,
    /// Each call's kind and title, which later updates of it may leave out.
    calls: HashMap<String, (Option<ToolKind>, String)>,
    /// The calls whose output so far came from their terminal, which the next piece of it adds to.
    termed: HashSet<String>,
    next: u64,
    pub title: Option<String>,
    pub cost: Option<String>,
    /// How many tokens the context holds and how many it can, as the agent last said.
    pub context: Option<(u64, u64)>,
    /// A history is being replayed into it: what comes has no times of its own.
    replaying: bool,
    /// The model the replies now coming are written by, as the chat had it when its message went.
    pub model: Option<ModelRef>,
    /// Where another agent said the person's messages can be branched at.
    pub cursors: crate::cursors::Cursors,
    /// How many of the first messages are a moved chat's conversation before its session, which the session's
    /// own places leave out.
    pub earlier: usize,
    /// Moves whenever the transcript may have changed, so what reads it again only then (find in the chat) knows.
    pub version: u64,
    /// The run under way: from the person's message that started it until the agent is done, however many
    /// messages were sent into it meanwhile.
    run: Option<Run>,
    /// The files each finished run changed, by the id of the message that started it, as the timeline's list of
    /// changed files under a run reads them.
    pub diffs: HashMap<String, Vec<Value>>,
    /// What each run used, by the message it started from, as the agent counted it at the run's end.
    pub usage: HashMap<String, codezal_protocol::Usage>,
    /// Lines made while a run went, for its end.
    markers: Vec<NoticeKind>,
    /// The run that ended last in the window, by the message it started from, for the files found after its end
    /// that it changed.
    last_run: Option<String>,
    /// The files found that each turn of an earlier opening changed (see [`crate::turn_files`]), by the id of
    /// the turn's last call, for the replay to list them again.
    pub kept: HashMap<String, Vec<Value>>,
}

struct Run {
    from: String,
    /// Each file changed: its text before the run's first change to it, and after its last.
    files: Vec<(String, Option<String>, String)>,
    /// Its calls, which name the files kept for it.
    calls: Vec<String>,
}

/// Versions are drawn from one count, so a chat opened again never repeats a number its earlier fold had.
static VERSIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_version() -> u64 {
    VERSIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Fold {
    pub fn new(session: &str) -> Self {
        Fold {
            transcript: Transcript {
                session: session.into(),
                messages: Vec::new(),
            },
            open: None,
            calls: HashMap::new(),
            termed: HashSet::new(),
            next: 0,
            title: None,
            cost: None,
            context: None,
            replaying: false,
            model: None,
            cursors: Default::default(),
            earlier: 0,
            version: next_version(),
            run: None,
            diffs: HashMap::new(),
            usage: HashMap::new(),
            markers: Vec::new(),
            last_run: None,
            kept: HashMap::new(),
        }
    }

    /// The transcript changed, or may have.
    pub fn touch(&mut self) {
        self.version = next_version();
    }

    /// A fold the agent replays a stored history into, as `session/load` and going back do.
    pub fn replay(session: &str) -> Self {
        Fold {
            replaying: true,
            ..Fold::new(session)
        }
    }

    /// Whether a stored history is being replayed into it.
    pub fn replaying(&self) -> bool {
        self.replaying
    }

    /// The replay is over: the last reply is finished, and what comes next runs now.
    pub fn replayed(&mut self, now: i64) {
        self.touch();
        self.end(Ended::Done, now);
        self.replaying = false;
    }

    /// A line the window adds between messages, such as a change of model the person made. One made while a run
    /// goes waits for its end, so it does not sit under a reply still being written.
    pub fn marker(&mut self, kind: NoticeKind) {
        if self.run.is_some() {
            self.markers.push(kind);
            return;
        }
        let id = self.id("n");
        self.transcript
            .messages
            .push(Message::Notice(Notice { id, kind }));
        self.touch();
    }

    fn id(&mut self, prefix: &str) -> String {
        self.next += 1;
        // A replayed message's id is kept apart from those sent in the window, whose send times are recorded by id.
        let replayed = if self.replaying { "r" } else { "" };
        format!(
            "{replayed}{prefix}{}-{:05}",
            self.transcript.session, self.next
        )
    }

    /// The person's words: they close the reply before them, and the agent's next output starts a new one.
    /// The person's words, as sent from the window; the id they show under.
    pub fn user(&mut self, text: &str, now: i64) -> String {
        self.said(text, None, now)
    }

    /// The person's words and the pictures that went with them, which show over the message.
    pub fn user_with(&mut self, text: &str, pictures: &[Attachment], now: i64) -> String {
        let id = self.said(text, None, now);
        set_user_files(&id, pictures.to_vec());
        id
    }

    /// Takes back the person's message shown under `id`, as when the agent refused it; true when it was there.
    pub fn unsay(&mut self, id: &str) -> bool {
        self.touch();
        let Some(at) = self
            .transcript
            .messages
            .iter()
            .position(|m| matches!(m, Message::User { id: i, .. } if i == id))
        else {
            return false;
        };
        self.transcript.messages.remove(at);
        set_user_files(id, Vec::new());
        if self.run.as_ref().is_some_and(|r| r.from == id) {
            self.run = None;
            self.flush_markers();
        }
        // The reply the agent's output goes to keeps its place.
        self.open = match self.open {
            Some(o) if o > at => Some(o - 1),
            o => o,
        };
        true
    }

    /// The person's words, with the agent's id for them when it replays them.
    fn said(&mut self, text: &str, theirs: Option<&str>, now: i64) -> String {
        self.touch();
        self.close(now);
        // A replayed history says nothing of when its runs ended: each message the person sent starts one.
        if self.replaying {
            self.finish_run();
        }
        let id = self.id("u");
        if self.run.is_none() {
            self.run = Some(Run {
                from: id.clone(),
                files: Vec::new(),
                calls: Vec::new(),
            });
        }
        self.cursors.said(&id, theirs, text);
        if !self.replaying {
            set_user_created(&id, now);
        }
        self.transcript.messages.push(Message::User {
            id: id.clone(),
            text: crate::attach::without_labels(text).to_owned(),
        });
        id
    }

    /// A picture replayed from a stored prompt goes over the person's message it came with.
    fn replayed_picture(&mut self, data: &str, mime: &str) {
        let Some(Message::User { id, text }) = self.transcript.messages.last_mut() else {
            return;
        };
        *text = crate::attach::without_labels(text).to_owned();
        let mut files = user_files(id).to_vec();
        if let Some(a) = crate::attach::replayed(data, mime, files.len() + 1) {
            files.push(a);
            set_user_files(id, files);
        }
    }

    /// Ends the turn that ran: a reply still open is finished, its unfinished calls with it.
    pub fn end(&mut self, how: Ended, now: i64) {
        self.touch();
        // A message sent during the turn splits its replies; a call still running in an earlier one ends too.
        let why = match &how {
            Ended::Done => None,
            Ended::Stopped => Some("stopped"),
            Ended::Failed(e) => Some(e.as_str()),
        };
        if let Some(why) = why {
            for m in &mut self.transcript.messages {
                if let Message::Assistant(a) = m {
                    stop_calls(a, why);
                }
            }
        }
        if let Some(a) = self.open_reply() {
            if let Ended::Failed(e) = &how {
                a.error = Some(e.clone());
            }
        } else if let Ended::Failed(e) = how {
            // A turn that failed before any output still says why.
            let id = self.id("n");
            self.transcript.messages.push(Message::Notice(Notice {
                id,
                kind: NoticeKind::Text(e),
            }));
        }
        self.close(now);
        self.finish_run();
    }

    /// What the run used, as the agent counted it at its end.
    pub fn used(&mut self, usage: Option<codezal_protocol::Usage>) {
        if let (Some(u), Some(run)) = (usage, &self.run) {
            self.usage.insert(run.from.clone(), u);
            self.touch();
        }
    }

    /// The run is over: what it changed is kept for the list under it, and the timeline is told where it ended.
    fn finish_run(&mut self) {
        let Some(run) = self.run.take() else {
            return;
        };
        if !run.files.is_empty() {
            let files = run
                .files
                .iter()
                .map(|(path, old, new)| changed_file(path, old.as_deref(), new))
                .collect();
            self.diffs.insert(run.from.clone(), files);
        }
        if self.replaying {
            let kept = run
                .calls
                .iter()
                .rev()
                .find_map(|c| self.kept.get(c))
                .cloned();
            if let Some(kept) = kept {
                self.add_files(&run.from, kept);
            }
        } else {
            self.last_run = Some(run.from);
        }
        let id = self.id("n");
        self.transcript.messages.push(Message::Notice(Notice {
            id,
            kind: NoticeKind::Idle,
        }));
        self.flush_markers();
    }

    /// Files the run that ended last changed beside those its edit tools told of, found once it ended.
    pub fn found(&mut self, files: Vec<Value>) {
        if let Some(from) = self.last_run.clone() {
            self.add_files(&from, files);
        }
    }

    /// Adds files to the list under the run started by message `from`, each once. A reply of the run names them
    /// too, as the timeline lists a run's files only when one of its replies changed some.
    fn add_files(&mut self, from: &str, files: Vec<Value>) {
        let list = self.diffs.entry(from.to_owned()).or_default();
        let mut added = Vec::new();
        for f in files {
            let Some(path) = f.get("file").and_then(Value::as_str).map(str::to_owned) else {
                continue;
            };
            let listed = list.iter().any(|l| {
                l.get("file")
                    .and_then(Value::as_str)
                    .is_some_and(|p| crate::turn_files::same_file(p, &path))
            });
            if !listed {
                list.push(f);
                added.push(path);
            }
        }
        if added.is_empty() {
            return;
        }
        let start = self
            .transcript
            .messages
            .iter()
            .position(|m| matches!(m, Message::User { id, .. } if id == from));
        let reply = start.and_then(|at| {
            self.transcript
                .messages
                .iter_mut()
                .skip(at)
                .rev()
                .find_map(|m| match m {
                    Message::Assistant(a) => Some(a),
                    _ => None,
                })
        });
        if let Some(a) = reply {
            for path in added {
                if !a.changed.contains(&path) {
                    a.changed.push(path);
                }
            }
        }
        self.touch();
    }

    fn flush_markers(&mut self) {
        for kind in std::mem::take(&mut self.markers) {
            self.marker(kind);
        }
    }

    /// A call changed file `path` from `old` (none: it was made) to `new`: the run keeps it, and the reply the
    /// call is in names it.
    fn changed(&mut self, call: &str, path: &str, old: Option<&str>, new: &str) {
        if let Some(run) = &mut self.run {
            match run.files.iter_mut().find(|(p, ..)| p == path) {
                Some((_, _, last)) => *last = new.to_owned(),
                None => run
                    .files
                    .push((path.to_owned(), old.map(str::to_owned), new.to_owned())),
            }
        }
        let reply = self
            .transcript
            .messages
            .iter_mut()
            .rev()
            .find_map(|m| match m {
                Message::Assistant(a)
                    if a.parts
                        .iter()
                        .any(|p| matches!(p, Part::Tool { id, .. } if id == call)) =>
                {
                    Some(a)
                }
                _ => None,
            });
        if let Some(a) = reply
            && !a.changed.iter().any(|p| p == path)
        {
            a.changed.push(path.to_owned());
        }
    }

    fn close(&mut self, now: i64) {
        if let Some(a) = self.open_reply() {
            finish_reasoning(a, now);
            a.completed.get_or_insert(now);
        }
        self.open = None;
    }

    fn open_reply(&mut self) -> Option<&mut Assistant> {
        match self.transcript.messages.get_mut(self.open?) {
            Some(Message::Assistant(a)) => Some(a),
            _ => None,
        }
    }

    /// The reply the agent's output goes to, opened at its first output.
    fn reply(&mut self, now: i64) -> Option<&mut Assistant> {
        if self.open_reply().is_none() {
            let id = self.id("a");
            let (created, model) = if self.replaying {
                (0, None)
            } else {
                (now, self.model.clone())
            };
            self.transcript.messages.push(Message::Assistant(Assistant {
                id,
                created,
                model,
                ..Default::default()
            }));
            self.open = Some(self.transcript.messages.len() - 1);
        }
        self.open_reply()
    }

    pub fn apply(&mut self, update: &SessionUpdate, now: i64) {
        // A subagent's own work is shown on its page (see `crate::subagent`), not among the chat's.
        if crate::subagent::parent_call(update).is_some() {
            return;
        }
        self.touch();
        match update {
            SessionUpdate::UserMessageChunk {
                content:
                    ContentBlock::Image {
                        data, mime_type, ..
                    },
                ..
            } => self.replayed_picture(data, mime_type),
            SessionUpdate::UserMessageChunk {
                content,
                meta,
                message_id,
            } => {
                // The conversation before the session, sent ahead of a moved chat's first message, is shown as it was.
                let text = crate::handoff::strip(&block_text(content)).to_owned();
                let news = meta
                    .as_ref()
                    .and_then(|m| m.pointer("/codezal/news"))
                    .and_then(Value::as_bool)
                    == Some(true);
                // The message `/goal <text>` stood for reads as it was typed.
                let text = if news {
                    text
                } else {
                    crate::goal::typed(&text).unwrap_or(text)
                };
                if !news && is_compact_summary(&text) {
                    // Claude's agent compacts an idle chat on its own and sends the summary it keeps for the model
                    // as a user message. Shown as the person's, it buried the chat under a page they never wrote,
                    // and a chat ending on their message read as waiting for an answer that was never coming.
                    let id = self.id("n");
                    self.transcript.messages.push(Message::Notice(Notice {
                        id,
                        kind: NoticeKind::Text(crate::words::compacted().to_owned()),
                    }));
                    self.open = None;
                } else if news {
                    // News the agent put in for the model (a background command ended): not the person's words.
                    let id = self.id("n");
                    let text = crate::goal::note_line(&text).unwrap_or(text);
                    self.transcript.messages.push(Message::Notice(Notice {
                        id,
                        kind: NoticeKind::Text(text),
                    }));
                    // What the model says after the news is a reply of its own, under the news.
                    self.open = None;
                } else if self.open.is_none()
                    && let Some(Message::User { text: last, .. }) =
                        self.transcript.messages.last_mut()
                {
                    // One message replayed in several parts; the line naming its pictures is not shown.
                    let text = crate::attach::without_labels(&text);
                    if !text.is_empty() {
                        if !last.is_empty() {
                            last.push_str("\n\n");
                        }
                        last.push_str(text);
                    }
                } else {
                    self.said(&text, message_id.as_deref(), now);
                }
            }
            SessionUpdate::AgentMessageChunk {
                content,
                message_id,
                ..
            } => {
                self.cursors.saw("agent_message", message_id.as_deref());
                let text = block_text(content);
                if let Some(a) = self.reply(now) {
                    finish_reasoning(a, now);
                    if !matches!(a.parts.last(), Some(Part::Text { .. })) {
                        a.parts.push(Part::Text {
                            text: String::new(),
                        });
                    }
                    if let Some(Part::Text { text: t }) = a.parts.last_mut() {
                        t.push_str(&text);
                    }
                }
            }
            SessionUpdate::AgentThoughtChunk {
                content,
                message_id,
                ..
            } => {
                self.cursors.saw("agent_thought", message_id.as_deref());
                let text = block_text(content);
                if let Some(a) = self.reply(now) {
                    match a.parts.last_mut() {
                        Some(Part::Reasoning {
                            text: t,
                            completed: None,
                            ..
                        }) => t.push_str(&text),
                        _ => a.parts.push(Part::Reasoning {
                            text,
                            started: now,
                            completed: None,
                        }),
                    }
                }
            }
            SessionUpdate::ToolCall(call) => {
                self.cursors.saw("tool_call", Some(&call.tool_call_id));
                if let Some(run) = &mut self.run {
                    run.calls.push(call.tool_call_id.clone());
                }
                self.calls
                    .insert(call.tool_call_id.clone(), (call.kind, call.title.clone()));
                let raw = call.raw_input.clone().unwrap_or(Value::Null);
                let (name, input) = crate::tool::shape(call.kind, &call.title, &raw);
                // A subagent's row names its page by the call, which the window keeps its work under.
                let metadata = if crate::subagent::starts_one(call.meta.as_ref()) {
                    json!({ "sessionID": call.tool_call_id })
                } else {
                    json!({})
                };
                if let Some(a) = self.reply(now) {
                    finish_reasoning(a, now);
                    a.parts.push(Part::Tool {
                        id: call.tool_call_id.clone(),
                        name,
                        status: status(call.status),
                        title: call.title.clone(),
                        input,
                        files: Vec::new(),
                        metadata,
                    });
                }
                let update = ToolCallUpdate {
                    tool_call_id: call.tool_call_id.clone(),
                    content: Some(call.content.clone()),
                    ..Default::default()
                };
                self.update_call(&update);
            }
            SessionUpdate::ToolCallUpdate(u) => self.update_call(u),
            SessionUpdate::CursorUpdate {
                cursor_id,
                anchor,
                capabilities,
            } => self.cursors.announced(cursor_id, anchor, capabilities),
            SessionUpdate::SessionInfoUpdate { title: Some(t), .. } => self.title = Some(t.clone()),
            SessionUpdate::UsageUpdate {
                used, size, cost, ..
            } => {
                if *size > 0 {
                    self.context = Some((*used, *size));
                }
                if let Some(c) = cost {
                    self.cost = Some(format!("{:.2} {}", c.amount, c.currency));
                }
            }
            _ => {}
        }
    }

    fn update_call(&mut self, u: &ToolCallUpdate) {
        let termed = self.termed.contains(&u.tool_call_id);
        let (kind, title) = self
            .calls
            .get(&u.tool_call_id)
            .cloned()
            .unwrap_or((u.kind, String::new()));
        let Some(Part::Tool {
            name,
            status: st,
            title: t,
            input,
            metadata,
            files,
            ..
        }) = self.find_call(&u.tool_call_id)
        else {
            return;
        };
        if let Some(new) = &u.title {
            *t = new.clone();
        }
        if let Some(raw) = &u.raw_input {
            let shown = if title.is_empty() { t.clone() } else { title };
            (*name, *input) = crate::tool::shape(kind.or(u.kind), &shown, raw);
        }
        if let Some(s) = u.status {
            *st = status(Some(s));
        }
        let mut output = String::new();
        let mut changes = Vec::new();
        let mut pictures = Vec::new();
        for c in u.content.iter().flatten() {
            match c {
                // A picture the call read shows under it, named by the file it came from so a press shows the file.
                ToolCallContent::Content {
                    content:
                        ContentBlock::Image {
                            data, mime_type, ..
                        },
                } => {
                    if let Some(mut a) =
                        crate::attach::replayed(data, mime_type, pictures.len() + 1)
                    {
                        if let Some(path) = input["filePath"].as_str().filter(|p| !p.is_empty()) {
                            a.name = path.to_owned();
                        }
                        pictures.push(a);
                    }
                }
                ToolCallContent::Content { content } => output.push_str(&block_text(content)),
                // The whole file before and after: the diff view draws it better than the replacements alone.
                ToolCallContent::Diff {
                    path,
                    old_text,
                    new_text,
                } if name == "edit" || name == "write" => {
                    *name = "edit".into();
                    *input = json!({ "filePath": path, "oldString": old_text.clone().unwrap_or_default(), "newString": new_text });
                    if *st != ToolStatus::Error {
                        changes.push((path.clone(), old_text.clone(), new_text.clone()));
                    }
                }
                _ => {}
            }
        }
        // An agent told that the window reads terminals sends a command's output in `_meta`: all of it so far, or
        // the next piece. It stands for the command's output as content text does for others.
        // A piece adds to what the terminal showed before; the first one replaces what the call showed otherwise,
        // such as the text of a refusal, which the terminal then shows again.
        let meta = u.meta.as_ref();
        let mut from_terminal = false;
        if let Some(all) = meta
            .and_then(|m| m.pointer("/terminal_output/data"))
            .and_then(Value::as_str)
        {
            output = all.to_owned();
            from_terminal = true;
        } else if let Some(more) = meta
            .and_then(|m| m.pointer("/terminal_output_delta/data"))
            .and_then(Value::as_str)
        {
            let before = if termed {
                metadata["output"].as_str().unwrap_or("")
            } else {
                ""
            };
            output = format!("{before}{more}");
            from_terminal = true;
        }
        if !output.is_empty() {
            metadata["output"] = output.clone().into();
            if *st == ToolStatus::Error {
                set_error(metadata, &output);
            }
        } else if u.status == Some(ToolCallStatus::Failed)
            && let Some(before) = metadata["output"].as_str().map(str::to_owned)
        {
            // The output came in an update of its own, before the one that says the command failed.
            set_error(metadata, &before);
        }
        // Each update carries the call's whole content, so its pictures stand for those before.
        if !pictures.is_empty() {
            *files = pictures;
        }
        if from_terminal {
            self.termed.insert(u.tool_call_id.clone());
        }
        for (path, old, new) in changes {
            self.changed(&u.tool_call_id, &path, old.as_deref(), &new);
        }
    }

    fn find_call(&mut self, id: &str) -> Option<&mut Part> {
        self.transcript
            .messages
            .iter_mut()
            .rev()
            .find_map(|m| match m {
                Message::Assistant(a) => a
                    .parts
                    .iter_mut()
                    .find(|p| matches!(p, Part::Tool { id: i, .. } if i == id)),
                _ => None,
            })
    }
}

fn status(s: Option<ToolCallStatus>) -> ToolStatus {
    match s {
        Some(ToolCallStatus::Completed) => ToolStatus::Completed,
        Some(ToolCallStatus::Failed) => ToolStatus::Error,
        Some(ToolCallStatus::InProgress) => ToolStatus::Running,
        Some(ToolCallStatus::Pending) | None => ToolStatus::Pending,
    }
}

fn stop_calls(a: &mut Assistant, why: &str) {
    for p in &mut a.parts {
        if let Part::Tool {
            status, metadata, ..
        } = p
            && matches!(status, ToolStatus::Pending | ToolStatus::Running)
        {
            *status = ToolStatus::Error;
            set_error(metadata, why);
        }
    }
}

/// Keeps a failed call's message where the timeline's error card reads it.
fn set_error(metadata: &mut Value, message: &str) {
    if let Value::Object(m) = opencode_kit::model::tool_error_metadata(message) {
        for (k, v) in m {
            metadata[k] = v;
        }
    }
}

fn finish_reasoning(a: &mut Assistant, now: i64) {
    for p in &mut a.parts {
        if let Part::Reasoning {
            completed: c @ None,
            ..
        } = p
        {
            *c = Some(now);
        }
    }
}

/// One file a run changed, as the list of changed files draws it: its patch and how many lines came and went.
fn changed_file(path: &str, old: Option<&str>, new: &str) -> Value {
    let diff = rune_kit::diff::FileDiff::from_texts(path, old.unwrap_or_default(), new);
    // ACP's diff has no deletion: a file is made or changed.
    let status = if old.is_none() { "added" } else { "modified" };
    json!({
        "file": path,
        "patch": diff.patch(),
        "additions": diff.additions(),
        "deletions": diff.deletions(),
        "status": status,
    })
}

fn block_text(b: &ContentBlock) -> String {
    match b {
        ContentBlock::Text { text } => text.clone(),
        ContentBlock::ResourceLink { name, uri, .. } => format!("[{name}]({uri})"),
        ContentBlock::Image { .. } => "[image]".into(),
        _ => String::new(),
    }
}

/// Whether a user message is the summary Claude Code keeps after compacting, by the words it always opens with;
/// Claude's agent marks it no other way.
fn is_compact_summary(text: &str) -> bool {
    text.trim_start()
        .starts_with("This session is being continued from a previous conversation")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Updates as the agent writes them, one JSON object a line, the way a recording keeps them.
    fn feed(fold: &mut Fold, lines: &str) {
        for (i, line) in lines.lines().filter(|l| !l.trim().is_empty()).enumerate() {
            let update: SessionUpdate =
                serde_json::from_str(line).unwrap_or_else(|e| panic!("{line}: {e}"));
            fold.apply(&update, 1000 + i as i64);
        }
    }

    fn reply(fold: &Fold, at: usize) -> &Assistant {
        match &fold.transcript.messages[at] {
            Message::Assistant(a) => a,
            m => panic!("not a reply: {m:?}"),
        }
    }

    #[test]
    fn a_command_output_read_from_its_terminal_stands_for_its_output() {
        let mut f = Fold::new("s1");
        f.user("build it", 1);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"tool_call","toolCallId":"c1","title":"make","kind":"execute","status":"pending","rawInput":{"command":"make"},"content":[{"type":"terminal","terminalId":"c1"}],"_meta":{"terminal_info":{"terminal_id":"c1"}}}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"in_progress"}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","_meta":{"terminal_output_delta":{"terminal_id":"c1","data":"cc a.c\n"}}}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","_meta":{"terminal_output_delta":{"terminal_id":"c1","data":"error\n"}}}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"failed","content":[{"type":"terminal","terminalId":"c1"}],"_meta":{"terminal_exit":{"terminal_id":"c1","exit_code":2,"signal":null}}}
        "#,
        );
        match &reply(&f, 1).parts[0] {
            Part::Tool {
                status, metadata, ..
            } => {
                assert_eq!(status, &ToolStatus::Error);
                assert_eq!(metadata["output"], "cc a.c\nerror\n");
            }
            p => panic!("not a call: {p:?}"),
        }
    }

    #[test]
    fn a_refused_command_shows_its_refusal_once() {
        // As Claude Code's agent sends it: the refusal as content, then again as the terminal's output.
        let mut f = Fold::new("s1");
        f.user("run it", 1);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"tool_call","toolCallId":"c1","title":"exit 3","kind":"execute","status":"pending","rawInput":{"command":"exit 3"},"content":[{"type":"terminal","terminalId":"c1"}],"_meta":{"terminal_info":{"terminal_id":"c1"}}}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"failed","content":[{"type":"content","content":{"type":"text","text":"Bash was not run."}}]}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","_meta":{"terminal_output_delta":{"terminal_id":"c1","data":"Bash was not run."}}}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","content":[{"type":"terminal","terminalId":"c1"}],"_meta":{"terminal_exit":{"terminal_id":"c1","exit_code":null,"signal":null}}}
        "#,
        );
        match &reply(&f, 1).parts[0] {
            Part::Tool { metadata, .. } => assert_eq!(metadata["output"], "Bash was not run."),
            p => panic!("not a call: {p:?}"),
        }
    }

    #[test]
    fn a_picture_a_call_read_shows_under_the_call_by_its_file() {
        let mut f = Fold::new("s1");
        f.user("look at the shot", 1);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"tool_call","toolCallId":"c1","title":"Read","kind":"read","status":"pending","rawInput":{"path":"/tmp/shot.png"}}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"Read image file /tmp/shot.png [image/png]"}},{"type":"content","content":{"type":"image","mimeType":"image/png","data":"aGk="}}]}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed"}
        "#,
        );
        let a = reply(&f, 1);
        match &a.parts[0] {
            Part::Tool {
                files, metadata, ..
            } => {
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].name, "/tmp/shot.png");
                assert_eq!(&files[0].bytes[..], b"hi");
                // The picture is not named again in the call's output.
                assert_eq!(
                    metadata["output"],
                    "Read image file /tmp/shot.png [image/png]"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_live_turn_streams_into_one_reply() {
        let mut f = Fold::new("s1");
        f.user("list the files", 1);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Looking"}}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Let me "}}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"look."}}
            {"sessionUpdate":"tool_call","toolCallId":"c1","title":"ls","kind":"execute","status":"pending","rawInput":{"command":"ls"}}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"in_progress"}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"a.txt\n"}}]}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"One file."}}
        "#,
        );
        f.end(Ended::Done, 2000);
        // The reply, and where the run ended.
        assert_eq!(f.transcript.messages.len(), 3);
        assert!(
            matches!(&f.transcript.messages[2], Message::Notice(n) if n.kind == NoticeKind::Idle)
        );
        let a = reply(&f, 1);
        assert_eq!(a.completed, Some(2000));
        assert!(matches!(
            &a.parts[0],
            Part::Reasoning {
                completed: Some(_),
                ..
            }
        ));
        assert!(matches!(&a.parts[1], Part::Text { text } if text == "Let me look."));
        match &a.parts[2] {
            Part::Tool {
                name,
                status,
                metadata,
                ..
            } => {
                assert_eq!((name.as_str(), status), ("bash", &ToolStatus::Completed));
                assert_eq!(metadata["output"], "a.txt\n");
            }
            p => panic!("{p:?}"),
        }
        assert!(matches!(&a.parts[3], Part::Text { text } if text == "One file."));
    }

    #[test]
    fn a_compaction_summary_is_a_note_and_not_the_persons_message() {
        let mut f = Fold::new("s1");
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hello"}}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hi."}}
        "#,
        );
        f.end(Ended::Done, 10);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"This session is being continued from a previous conversation that ran out of context.\n\nSummary:\n1. Done."}}
        "#,
        );
        assert!(
            matches!(f.transcript.messages.last(), Some(Message::Notice(Notice { kind: NoticeKind::Text(t), .. })) if t == crate::words::compacted())
        );
        assert!(
            !f.transcript.busy(),
            "a chat ending on the summary waits for nothing"
        );
        let users = f
            .transcript
            .messages
            .iter()
            .filter(|m| matches!(m, Message::User { .. }))
            .count();
        assert_eq!(users, 1);
    }

    #[test]
    fn a_replayed_history_opens_a_reply_after_each_message() {
        let mut f = Fold::new("s1");
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hello"}}
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"and more"}}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hi."}}
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"again"}}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Yes."}}
        "#,
        );
        f.end(Ended::Done, 5000);
        let kinds: Vec<_> = f
            .transcript
            .messages
            .iter()
            .filter(|m| !matches!(m, Message::Notice(_)))
            .map(|m| matches!(m, Message::User { .. }))
            .collect();
        assert_eq!(kinds, [true, false, true, false]);
        assert!(
            matches!(&f.transcript.messages[0], Message::User { text, .. } if text == "hello\n\nand more")
        );
        assert!(reply(&f, 1).completed.is_some() && reply(&f, 3).completed == Some(5000));
    }

    #[test]
    fn a_replayed_history_has_no_times_and_a_new_message_has_its_own() {
        let mut f = Fold::replay("s2");
        f.model = Some(ModelRef {
            id: "m".into(),
            ..Default::default()
        });
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"old"}}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Old answer."}}
        "#,
        );
        f.replayed(5000);
        let old = f.transcript.messages[0].id().to_owned();
        assert_eq!(opencode_kit::model::user_created(&old), None);
        assert_eq!((reply(&f, 1).created, &reply(&f, 1).model), (0, &None));
        f.user("new", 6000);
        feed(
            &mut f,
            r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"New answer."}}"#,
        );
        // The replayed run ended where the replay did.
        let new = f.transcript.messages[3].id().to_owned();
        assert_eq!(opencode_kit::model::user_created(&new), Some(6000));
        assert_eq!(
            reply(&f, 4).model.as_ref().map(|m| m.id.as_str()),
            Some("m")
        );
    }

    #[test]
    fn a_run_lists_each_file_it_changed_once_from_its_first_text_to_its_last() {
        let mut f = Fold::new("d1");
        let from = f.user("edit", 1);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"tool_call","toolCallId":"e1","title":"Edit a.txt","kind":"edit","status":"pending","rawInput":{"path":"a.txt"}}
            {"sessionUpdate":"tool_call_update","toolCallId":"e1","status":"completed","content":[{"type":"diff","path":"a.txt","oldText":"one\n","newText":"two\n"}]}
            {"sessionUpdate":"tool_call","toolCallId":"e2","title":"Edit a.txt","kind":"edit","status":"pending","rawInput":{"path":"a.txt"}}
            {"sessionUpdate":"tool_call_update","toolCallId":"e2","status":"completed","content":[{"type":"diff","path":"a.txt","oldText":"two\n","newText":"three\n"}]}
            {"sessionUpdate":"tool_call","toolCallId":"w1","title":"Write b.txt","kind":"edit","status":"pending","rawInput":{"path":"b.txt"}}
            {"sessionUpdate":"tool_call_update","toolCallId":"w1","status":"completed","content":[{"type":"diff","path":"b.txt","newText":"new\n"}]}
        "#,
        );
        // A message sent into the run belongs to it.
        f.user("also", 2);
        f.end(Ended::Done, 3);
        let files = &f.diffs[&from];
        assert_eq!(files.len(), 2);
        assert_eq!(
            (&files[0]["file"], &files[0]["status"]),
            (&json!("a.txt"), &json!("modified"))
        );
        assert!(files[0]["patch"].as_str().unwrap().contains("-one\n+three"));
        assert_eq!(
            (&files[1]["status"], &files[1]["additions"]),
            (&json!("added"), &json!(1))
        );
        assert_eq!(reply(&f, 1).changed, ["a.txt", "b.txt"]);
    }

    #[test]
    fn a_stopped_turn_ends_its_running_calls() {
        let mut f = Fold::new("s1");
        f.user("sleep", 1);
        feed(
            &mut f,
            r#"{"sessionUpdate":"tool_call","toolCallId":"c1","title":"sleep 100","kind":"execute","status":"in_progress","rawInput":{"command":"sleep 100"}}"#,
        );
        f.end(Ended::Stopped, 9);
        match &reply(&f, 1).parts[0] {
            Part::Tool { status, .. } => assert_eq!(status, &ToolStatus::Error),
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn a_new_fold_and_each_change_to_one_take_a_version_not_seen_before() {
        let mut f = Fold::new("v");
        let first = f.version;
        f.user("hi", 1);
        let after = f.version;
        assert_ne!(first, after);
        assert_ne!(Fold::new("v").version, after);
    }

    #[test]
    fn a_replayed_message_shows_its_pictures_in_place_of_the_line_naming_them() {
        let mut f = Fold::replay("pics");
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"look\n\n[Image #1]"}}
            {"sessionUpdate":"user_message_chunk","content":{"type":"image","mimeType":"image/png","data":"aGk="}}
            "#,
        );
        let Message::User { id, text } = &f.transcript.messages[0] else {
            panic!("not the person's message");
        };
        assert_eq!(text, "look");
        let files = user_files(id);
        assert_eq!(files.len(), 1);
        assert_eq!(&*files[0].bytes, b"hi");
    }

    #[test]
    fn a_message_sent_with_pictures_shows_them_until_it_is_taken_back() {
        let mut f = Fold::new("sent-pics");
        let picture = Attachment {
            mime: "image/png".into(),
            name: "a.png".into(),
            bytes: b"a"[..].into(),
            media: None,
        };
        let id = f.user_with("see\n\n[Image #1]", &[picture], 1);
        assert!(matches!(&f.transcript.messages[0], Message::User { text, .. } if text == "see"));
        assert_eq!(user_files(&id).len(), 1);
        f.unsay(&id);
        assert!(user_files(&id).is_empty());
    }

    #[test]
    fn a_message_sent_mid_turn_leaves_its_calls_in_the_reply_before_it() {
        let call = |id: &str| {
            format!(
                r#"{{"sessionUpdate":"tool_call","toolCallId":"{id}","title":"sleep","kind":"execute","status":"in_progress","rawInput":{{"command":"sleep 5"}}}}"#
            )
        };
        let status = |f: &Fold, at: usize| match &reply(f, at).parts[0] {
            Part::Tool { status, .. } => status.clone(),
            p => panic!("{p:?}"),
        };
        // The call ends after the message, in the reply it was made in.
        let mut f = Fold::new("s1");
        f.user("go", 1);
        feed(&mut f, &call("c1"));
        let shown = f.user("also this", 2);
        feed(
            &mut f,
            r#"{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed"}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}}"#,
        );
        assert_eq!(status(&f, 1), ToolStatus::Completed);
        assert!(matches!(&reply(&f, 3).parts[0], Part::Text { text } if text == "ok"));
        // Taken back, the message leaves the replies around it whole and the open one still taking output.
        assert!(f.unsay(&shown));
        feed(
            &mut f,
            r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" more"}}"#,
        );
        assert!(matches!(&reply(&f, 2).parts[0], Part::Text { text } if text == "ok more"));
        // A stopped turn ends a call still running in the reply before the message.
        let mut f = Fold::new("s1");
        f.user("go", 1);
        feed(&mut f, &call("c1"));
        f.user("also this", 2);
        f.end(Ended::Stopped, 9);
        assert_eq!(status(&f, 1), ToolStatus::Error);
    }

    #[test]
    fn a_failure_before_any_output_is_still_shown() {
        let mut f = Fold::new("s1");
        f.user("hi", 1);
        f.end(Ended::Failed("no provider".into()), 2);
        assert!(
            matches!(&f.transcript.messages[1], Message::Notice(Notice { kind: NoticeKind::Text(t), .. }) if t == "no provider")
        );
    }

    #[test]
    fn an_edit_takes_the_files_diff_when_it_comes() {
        let mut f = Fold::new("s1");
        f.user("fix", 1);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"tool_call","toolCallId":"e1","title":"Edit a.rs","kind":"edit","status":"pending","rawInput":{"path":"a.rs","edits":[{"oldText":"x","newText":"y"}]}}
            {"sessionUpdate":"tool_call_update","toolCallId":"e1","status":"completed","content":[{"type":"diff","path":"/w/a.rs","oldText":"let x;\n","newText":"let y;\n"}]}
        "#,
        );
        match &reply(&f, 1).parts[0] {
            Part::Tool { name, input, .. } => {
                assert_eq!(name, "edit");
                assert_eq!(input["oldString"], "let x;\n");
                assert_eq!(input["filePath"], "/w/a.rs");
            }
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn the_title_and_cost_are_kept() {
        let mut f = Fold::new("s1");
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"session_info_update","title":"Files"}
            {"sessionUpdate":"usage_update","used":10,"size":100,"cost":{"amount":0.012,"currency":"USD"}}
        "#,
        );
        assert_eq!(
            (f.title.as_deref(), f.cost.as_deref()),
            (Some("Files"), Some("0.01 USD"))
        );
    }

    #[test]
    fn a_marker_goes_after_what_was_said_and_moves_the_version() {
        let mut f = Fold::new("s1");
        f.user("hi", 0);
        // Made while the run goes, it waits for the run's end.
        f.marker(NoticeKind::Text("Thinking: High".into()));
        assert!(matches!(
            f.transcript.messages.last(),
            Some(Message::User { .. })
        ));
        f.end(Ended::Done, 1);
        assert!(matches!(
            f.transcript.messages.last(),
            Some(Message::Notice(Notice { kind: NoticeKind::Text(t), .. })) if t == "Thinking: High"
        ));
        let before = f.version;
        f.marker(NoticeKind::Text("Permission mode: Ask".into()));
        assert!(f.version > before);
        assert!(matches!(
            f.transcript.messages.last(),
            Some(Message::Notice(Notice { kind: NoticeKind::Text(t), .. })) if t == "Permission mode: Ask"
        ));
    }

    fn listed(f: &Fold, from: &str) -> Vec<String> {
        f.diffs
            .get(from)
            .into_iter()
            .flatten()
            .map(|e| e["file"].as_str().unwrap().to_owned())
            .collect()
    }

    fn found(path: &str) -> Value {
        json!({"file": path, "patch": "@@ -1 +1 @@\n-a\n+b\n", "additions": 1, "deletions": 1, "status": "modified"})
    }

    #[test]
    fn files_found_after_a_run_that_only_ran_commands_list_under_it_and_name_its_reply() {
        let mut f = Fold::new("d1");
        let from = f.user("format it", 1);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"tool_call","toolCallId":"c1","title":"cargo fmt","kind":"execute","status":"pending","rawInput":{"command":"cargo fmt"}}
            {"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed"}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Formatted."}}
        "#,
        );
        f.end(Ended::Done, 5);
        assert!(!f.diffs.contains_key(&from));
        let before = f.version;
        f.found(vec![found("/p/a.rs"), found("/p/b.rs")]);
        assert_eq!(listed(&f, &from), ["/p/a.rs", "/p/b.rs"]);
        // The timeline lists a run's files only when one of its replies changed some.
        assert_eq!(reply(&f, 1).changed, ["/p/a.rs", "/p/b.rs"]);
        assert!(f.version > before);
    }

    #[test]
    fn a_file_the_edit_tool_already_listed_is_not_listed_again() {
        let mut f = Fold::new("d1");
        let from = f.user("edit", 1);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"tool_call","toolCallId":"e1","title":"Edit a.rs","kind":"edit","status":"pending","rawInput":{"path":"/p/a.rs"}}
            {"sessionUpdate":"tool_call_update","toolCallId":"e1","status":"completed","content":[{"type":"diff","path":"/p/a.rs","oldText":"one\n","newText":"two\n"}]}
        "#,
        );
        f.end(Ended::Done, 5);
        f.found(vec![found("/p/a.rs"), found("/p/b.rs")]);
        assert_eq!(listed(&f, &from), ["/p/a.rs", "/p/b.rs"]);
        assert!(
            f.diffs[&from][0]["patch"]
                .as_str()
                .unwrap()
                .contains("-one\n+two")
        );
    }

    #[test]
    fn a_replayed_run_lists_again_the_files_kept_for_its_last_call() {
        let mut f = Fold::replay("d1");
        f.kept
            .insert("c2".into(), vec![found("/p/made_by_a_command.rs")]);
        feed(
            &mut f,
            r#"
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"first"}}
            {"sessionUpdate":"tool_call","toolCallId":"c1","title":"ls","kind":"execute","status":"completed","rawInput":{"command":"ls"}}
            {"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"second"}}
            {"sessionUpdate":"tool_call","toolCallId":"c2","title":"make","kind":"execute","status":"completed","rawInput":{"command":"make"}}
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Built."}}
        "#,
        );
        f.replayed(9);
        let users: Vec<String> = f
            .transcript
            .messages
            .iter()
            .filter(|m| matches!(m, Message::User { .. }))
            .map(|m| m.id().to_owned())
            .collect();
        assert!(listed(&f, &users[0]).is_empty());
        assert_eq!(listed(&f, &users[1]), ["/p/made_by_a_command.rs"]);
    }
}
