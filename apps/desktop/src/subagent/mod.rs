//! A subagent's own page: a press on its row in the chat opens its work where the chat stands, with a bar below
//! that says how it stands and leads back.
//!
//! Its work is kept as a chat of its own, by the call that started it. Claude Code's agent sends a subagent's
//! calls and words under the parent session, marked `_meta.claudeCode.parentToolUseId` with that call (its words
//! only to a client that asks for them, which the window does); Codezal's agent marks the calls
//! `_meta.codezal.parentToolCallId` and gives the whole work, words too, from `_codezal/session/history`. Either
//! way the marked updates belong to the subagent's page and not to the parent's chat (see [`crate::fold::Fold`]).
//!
//! Claude Code's agent tells nothing of a subagent's work when a chat is opened again, only of its call, so such a
//! row opens nothing; Codezal's agent gives its history at any time. A subagent Claude Code started in the
//! background has no end it says: its page shows its work as it comes and does not claim it runs.

pub mod view;

use std::collections::HashMap;

use codezal_protocol::{SessionUpdate, ToolCallStatus};
use rune::{Key, KeyEvent, Tx};
use serde_json::Value;

use crate::agent::Ask;
use crate::fold::Fold;
use crate::host::Host;

/// How often the open page of Codezal's running subagent asks for its history again.
const EVERY: f64 = 2.0;

/// How a subagent stands, as far as its call says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stands {
    Runs,
    Done,
    Failed,
    /// Started in the background: its call returned at once, and no end of its own is told.
    Behind,
}

/// One subagent, by the call that started it.
pub struct Child {
    /// The session of the chat that started it.
    pub parent: String,
    pub title: String,
    /// Its kind, as "general-purpose".
    pub agent: Option<String>,
    pub model: Option<String>,
    pub stands: Stands,
    /// When the window heard of it, and when its call ended, in ms: the time on its bar.
    pub started: i64,
    pub ended: Option<i64>,
    /// What it was asked, put first on its page once known.
    prompt: Option<String>,
    /// Codezal's agent: the subagent's own session, whose history is its work.
    history: Option<String>,
    /// Some of its work came: Claude Code's agent's, or a history.
    pub heard: bool,
    pub fold: Fold,
}

impl Child {
    fn new(parent: &str, call: &str, now: i64) -> Self {
        Child {
            started: now,
            ended: None,
            parent: parent.to_owned(),
            title: String::new(),
            agent: None,
            model: None,
            stands: Stands::Runs,
            prompt: None,
            history: None,
            heard: false,
            fold: Fold::new(call),
        }
    }

    /// Whether its page has something to show, or can ask for it.
    pub fn opens(&self) -> bool {
        self.heard || self.history.is_some()
    }

    fn set(&mut self, stands: Stands, now: i64) {
        if matches!(stands, Stands::Done | Stands::Failed) && self.ended.is_none() {
            self.ended = Some(now);
        }
        self.stands = stands;
    }

    fn asked(&mut self, prompt: &str, now: i64) {
        if self.prompt.is_none() && !prompt.trim().is_empty() {
            self.prompt = Some(prompt.to_owned());
            // Claude Code's agent sends no words of the person to a subagent: what it was asked comes first.
            if self.history.is_none() && self.fold.transcript.messages.is_empty() {
                self.fold.user(prompt, now);
            }
        }
    }
}

#[derive(Default)]
pub struct Subagents {
    /// Every chat's, so a page stays as it was while its chat is left.
    pub by_call: HashMap<String, Child>,
    /// The page shown, by its call.
    open: Option<String>,
    /// The clock when the open page's history was last asked for.
    asked: Option<f64>,
    /// The clock when the open page's bar was last drawn.
    beat: f64,
}

/// The call a subagent's update belongs to, from the mark either agent puts on it.
pub fn parent_call(update: &SessionUpdate) -> Option<&str> {
    let meta = match update {
        SessionUpdate::ToolCall(c) => c.meta.as_ref(),
        SessionUpdate::ToolCallUpdate(u) => u.meta.as_ref(),
        SessionUpdate::AgentMessageChunk { meta, .. }
        | SessionUpdate::AgentThoughtChunk { meta, .. } => meta.as_ref(),
        _ => None,
    }?;
    meta.pointer("/claudeCode/parentToolUseId")
        .or_else(|| meta.pointer("/codezal/parentToolCallId"))
        .and_then(Value::as_str)
}

/// Whether a call's `_meta` makes it one that starts a subagent: Claude Code's Agent (once Task) tool, or Codezal's
/// `subagent`.
pub fn starts_one(meta: Option<&Value>) -> bool {
    let Some(m) = meta else {
        return false;
    };
    matches!(
        m.pointer("/claudeCode/toolName").and_then(Value::as_str),
        Some("Agent" | "Task")
    ) || m.pointer("/codezal/subagent").and_then(Value::as_bool) == Some(true)
}

fn stands(status: ToolCallStatus) -> Stands {
    match status {
        ToolCallStatus::Pending | ToolCallStatus::InProgress => Stands::Runs,
        ToolCallStatus::Completed => Stands::Done,
        ToolCallStatus::Failed => Stands::Failed,
    }
}

/// Takes in one update of chat `session`, whichever chat it is: a call that starts a subagent, how one stands, or
/// a subagent's own work.
pub fn note(s: &mut Host, session: &str, update: &SessionUpdate) {
    let now = s.now_ms;
    let all = &mut s.subagents.by_call;
    if let Some(call) = parent_call(update) {
        let child = all
            .entry(call.to_owned())
            .or_insert_with(|| Child::new(session, call, now));
        child.fold.apply(&strip(update), now);
        child.heard |= child.history.is_none();
        return;
    }
    match update {
        SessionUpdate::ToolCall(c) if starts_one(c.meta.as_ref()) => {
            let child = all
                .entry(c.tool_call_id.clone())
                .or_insert_with(|| Child::new(session, &c.tool_call_id, now));
            child.title = c.title.clone();
            child.set(stands(c.status.unwrap_or(ToolCallStatus::Pending)), now);
            told(child, c.raw_input.as_ref(), c.meta.as_ref(), now);
        }
        SessionUpdate::ToolCallUpdate(u) => {
            let Some(child) = all.get_mut(&u.tool_call_id) else {
                return;
            };
            if let Some(t) = &u.title {
                child.title = t.clone();
            }
            if let Some(st) = u.status
                && child.stands != Stands::Behind
            {
                child.set(stands(st), now);
            }
            told(child, u.raw_input.as_ref(), u.meta.as_ref(), now);
        }
        _ => {}
    }
}

/// What a subagent's call says of it: its input, the model and the background Claude Code's answer names, and the
/// session Codezal's agent gives it.
fn told(child: &mut Child, input: Option<&Value>, meta: Option<&Value>, now: i64) {
    if let Some(i) = input {
        if let Some(d) = i.get("description").and_then(Value::as_str) {
            child.title = d.to_owned();
        }
        if let Some(a) = i
            .get("subagent_type")
            .or_else(|| i.get("agent"))
            .and_then(Value::as_str)
        {
            child.agent = Some(a.to_owned());
        }
        if let Some(p) = i
            .get("prompt")
            .or_else(|| i.get("task"))
            .and_then(Value::as_str)
        {
            child.asked(p, now);
        }
    }
    let Some(m) = meta else {
        return;
    };
    let answer = m.pointer("/claudeCode/toolResponse");
    if let Some(model) = answer
        .and_then(|r| r.get("resolvedModel"))
        .and_then(Value::as_str)
    {
        child.model = Some(model.to_owned());
    }
    if answer
        .and_then(|r| r.get("isAsync"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        child.stands = Stands::Behind;
    }
    if let Some(id) = m
        .pointer("/codezal/subagentSessionId")
        .and_then(Value::as_str)
    {
        child.history = Some(id.to_owned());
    }
}

/// A subagent's update as its own chat takes it: without the mark, which there names no other call.
fn strip(update: &SessionUpdate) -> SessionUpdate {
    let mut u = update.clone();
    let meta = match &mut u {
        SessionUpdate::ToolCall(c) => c.meta.as_mut(),
        SessionUpdate::ToolCallUpdate(c) => c.meta.as_mut(),
        SessionUpdate::AgentMessageChunk { meta, .. }
        | SessionUpdate::AgentThoughtChunk { meta, .. } => meta.as_mut(),
        _ => None,
    };
    if let Some(Value::Object(m)) = meta {
        if let Some(Value::Object(c)) = m.get_mut("claudeCode") {
            c.remove("parentToolUseId");
        }
        if let Some(Value::Object(c)) = m.get_mut("codezal") {
            c.remove("parentToolCallId");
        }
    }
    u
}

/// The work of Codezal's subagent `call`, from its history: its page is made again from it.
pub fn history_in(s: &mut Host, call: &str, updates: &[SessionUpdate]) {
    let now = s.now_ms;
    let Some(child) = s.subagents.by_call.get_mut(call) else {
        return;
    };
    let mut fold = Fold::new(call);
    for u in updates {
        fold.apply(u, now);
    }
    child.fold = fold;
    child.heard = true;
}

/// The page shown, when it is a subagent's of the open chat.
pub fn open(s: &Host) -> Option<&str> {
    let call = s.subagents.open.as_deref()?;
    let child = s.subagents.by_call.get(call)?;
    (Some(child.parent.as_str()) == s.session.as_deref()).then_some(call)
}

/// The subagent of a page, by its call.
pub fn child<'a>(s: &'a Host, call: &str) -> Option<&'a Child> {
    s.subagents.by_call.get(call)
}

/// The call of a row that opens a page, when its page has something to show.
pub fn opens<'a>(s: &'a Host, call: Option<&str>) -> Option<&'a str> {
    let (key, child) = s.subagents.by_call.get_key_value(call?)?;
    child.opens().then_some(key.as_str())
}

/// Opens the page of subagent `call`.
pub fn show(s: &mut Host, call: &str) {
    if !s.subagents.by_call.contains_key(call) {
        return;
    }
    s.subagents.open = Some(call.to_owned());
    s.subagents.asked = None;
    ask_history(s);
}

/// Back to the chat that started the subagent.
pub fn back(s: &mut Host) {
    s.subagents.open = None;
    s.subagents.asked = None;
}

/// Escape on a subagent's page leads back to its chat.
pub fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key != Key::Escape || open(s).is_none() {
        return false;
    }
    back(s);
    tx.instant();
    true
}

fn ask_history(s: &mut Host) {
    let Some(call) = open(s).map(str::to_owned) else {
        return;
    };
    let Some(child) = s.subagents.by_call.get(&call) else {
        return;
    };
    let Some(sub) = child.history.clone() else {
        return;
    };
    let session = child.parent.clone();
    s.subagents.asked = Some(s.clock);
    s.ask(Ask::History { session, sub, call });
}

/// Keeps the open page of a running subagent current: its bar's time each second, and Codezal's subagent's work
/// from its history. True when the page is to be drawn again.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    let Some(call) = open(s) else {
        return false;
    };
    let Some(c) = child(s, call) else {
        return false;
    };
    if c.stands != Stands::Runs {
        return false;
    }
    if c.history.is_some() && s.subagents.asked.is_none_or(|t| s.clock - t >= EVERY) {
        ask_history(s);
    }
    let a = &mut s.subagents;
    let due = s.clock - a.beat >= 1.0;
    if due {
        a.beat = s.clock;
    }
    tx.wake_after(std::time::Duration::from_secs_f64(
        (a.beat + 1.0 - s.clock).max(0.05),
    ));
    due
}

#[cfg(test)]
mod tests;
