//! What the agent sends: messages, thoughts, tool calls, plans and permission requests.

use super::*;

/// What a tool call's arguments add to its title: a command's timeout, the lines a read asks for.
pub(super) fn tool_detail(kind: Option<ToolKind>, input: Option<&Value>) -> String {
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

/// What a shell command does, as the model put it in the call's `description`, on one line; empty for any other
/// call or when it gave none.
pub(super) fn tool_about(kind: Option<ToolKind>, input: Option<&Value>) -> String {
    match (
        kind,
        input
            .and_then(|i| i.get("description"))
            .and_then(Value::as_str),
    ) {
        (Some(ToolKind::Execute), Some(d)) => d.split_whitespace().collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}

impl App {
    pub(super) fn tool_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .rev()
            .find(|e| matches!(e, Entry::Tool { id: i, .. } if i == id))
    }

    /// Adds answer text. During a turn it waits to be let out frame by frame; a replayed session is drawn at once.
    pub(super) fn agent_text(&mut self, text: String) {
        self.turn_out += text.chars().count();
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
        if self.busy() {
            self.pending = Some(Pending::new(entry, text));
        } else if let Some(Entry::Agent(s)) = self.entries.get_mut(entry) {
            s.push_str(&text);
        }
    }

    pub(super) fn show_pending(&mut self) {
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
    pub(super) fn flush_pending(&mut self) {
        if let Some(p) = self.pending.take() {
            let entry = p.entry;
            if let Some(Entry::Agent(s)) = self.entries.get_mut(entry) {
                s.push_str(&p.rest());
            }
        }
    }

    pub(super) fn on_agent(&mut self, ev: Event) {
        let answer_text = matches!(&ev, Event::Update(n) if matches!(
            n.update,
            SessionUpdate::AgentMessageChunk { content: ContentBlock::Text { .. }, .. }
        ));
        if !answer_text {
            self.flush_pending();
        }
        match ev {
            Event::Closed => {
                self.turn_ended();
                self.agent_gone = true;
            }
            Event::Wakeup { session_id } => self.on_wakeup(session_id),
            Event::Permission { request, reply } => {
                if Some(&request.session_id) == self.session.as_ref() {
                    // The change it asks to make is shown on the call, above the question.
                    if let Some(change) = update_diff(&request.tool_call) {
                        if let Some(Entry::Tool { diff, .. }) =
                            self.tool_mut(&request.tool_call.tool_call_id)
                        {
                            *diff = Some(change);
                        }
                    }
                    // The notice names the kind of call, not its title: a command's title is the command,
                    // which may hold a token, and notification centres keep what they are shown.
                    let what = match request.tool_call.kind {
                        Some(ToolKind::Execute) => "a command",
                        Some(ToolKind::Edit | ToolKind::Delete | ToolKind::Move) => {
                            "a change to files"
                        }
                        Some(ToolKind::Fetch) => "a fetch",
                        _ => "a tool",
                    };
                    self.permission = Some(Permission {
                        request,
                        reply,
                        selected: 0,
                    });
                    self.notify(crate::notify::Reason::Permission(what.to_string()));
                } else {
                    drop(reply);
                }
            }
            Event::Question { request, reply } => {
                let first = match request.questions.first() {
                    Some(q) if Some(&request.session_id) == self.session.as_ref() => {
                        q.question.clone()
                    }
                    _ => {
                        drop(reply);
                        return;
                    }
                };
                let form = crate::question::Form::new(request.questions.clone());
                self.question = Some(Asked {
                    request,
                    form,
                    reply,
                });
                self.notify(crate::notify::Reason::Question(first));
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
                        self.turn_out += text.chars().count();
                        match self.entries.last_mut() {
                            Some(Entry::Thought(s)) => s.push_str(&text),
                            // A model may send thinking with no words in it, which would draw as an empty line.
                            _ if text.trim().is_empty() => {}
                            _ => self.entries.push(Entry::Thought(text)),
                        }
                    }
                    SessionUpdate::UserMessageChunk {
                        content: ContentBlock::Text { text },
                        meta,
                        ..
                    } => {
                        self.entries.push(if is_news(meta.as_ref()) {
                            Entry::News(text)
                        } else {
                            Entry::User(text)
                        });
                    }
                    SessionUpdate::ToolCall(t) if parent_call(t.meta.as_ref()).is_some() => {
                        let parent = parent_call(t.meta.as_ref()).unwrap_or_default();
                        let title = short_title(t.title, &self.cwd);
                        if let Some(Entry::Tool { children, .. }) = self.tool_mut(&parent) {
                            children.push(SubCall {
                                id: t.tool_call_id,
                                title,
                                status: t.status.unwrap_or(ToolCallStatus::Pending),
                            });
                        }
                        self.subagent_went_on(&parent);
                    }
                    SessionUpdate::ToolCallUpdate(u) if parent_call(u.meta.as_ref()).is_some() => {
                        let parent = parent_call(u.meta.as_ref()).unwrap_or_default();
                        let renamed = u.title.map(|t| short_title(t, &self.cwd));
                        if let Some(Entry::Tool { children, .. }) = self.tool_mut(&parent) {
                            if let Some(c) = children.iter_mut().find(|c| c.id == u.tool_call_id) {
                                if let Some(s) = u.status {
                                    c.status = s;
                                }
                                if let Some(t) = renamed {
                                    c.title = t;
                                }
                            }
                        }
                        self.subagent_went_on(&parent);
                    }
                    SessionUpdate::ToolCall(t) => {
                        // The model wrote the call's arguments too, often more than its text: a long command,
                        // a file's new content.
                        self.turn_out += t
                            .raw_input
                            .as_ref()
                            .map_or(0, |v| v.to_string().chars().count());
                        if self.busy() {
                            self.tool_started
                                .insert(t.tool_call_id.clone(), Instant::now());
                        }
                        let (subagent, sub_session) = subagent_meta(t.meta.as_ref());
                        let title = short_title(t.title, &self.cwd);
                        self.entries.push(Entry::Tool {
                            id: t.tool_call_id,
                            detail: tool_detail(t.kind, t.raw_input.as_ref()),
                            about: tool_about(t.kind, t.raw_input.as_ref()),
                            kind: t.kind,
                            title,
                            status: t.status.unwrap_or(ToolCallStatus::Pending),
                            output: String::new(),
                            took: None,
                            children: Vec::new(),
                            subagent,
                            sub_session,
                            started: None,
                            looks: looks_only(t.meta.as_ref()),
                            diff: None,
                        })
                    }
                    SessionUpdate::ToolCallUpdate(u) => {
                        let text = update_text(&u);
                        let change = update_diff(&u);
                        let renamed = u.title.map(|t| short_title(t, &self.cwd));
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
                            diff,
                            ..
                        }) = self.tool_mut(&u.tool_call_id)
                        {
                            if change.is_some() {
                                *diff = change;
                            }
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
                            if let Some(t) = renamed {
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
                    SessionUpdate::UsageUpdate {
                        used, size, cost, ..
                    } => {
                        self.context = Some((used, size));
                        self.cost = cost;
                    }
                    SessionUpdate::AvailableCommandsUpdate { available_commands } => {
                        self.commands = available_commands
                            .iter()
                            .filter_map(crate::slash::AgentCommand::from_announced)
                            .collect();
                    }
                    _ => {}
                }
            }
        }
    }
}
