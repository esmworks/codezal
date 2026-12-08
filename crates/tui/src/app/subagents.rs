//! Subagents: their list, the view of one's work, moving between them and stopping one.

use super::*;

/// The rows of the subagent list: each subagent's name and task, and how it stands, the latest first.
/// The subagent call `step` places from `call` among those of the transcript, in their order and going round; none
/// when it is the only one.
pub(super) fn sibling(entries: &[Entry], call: &str, step: isize) -> Option<String> {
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
    if n <= 1 {
        return None;
    }
    calls
        .get((at + step).rem_euclid(n) as usize)
        .map(|call| (*call).to_string())
}

pub(super) fn agent_rows(entries: &[Entry]) -> Vec<crate::picker::Row> {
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
                    removes: false,
                })
            }
            _ => None,
        })
        .collect()
}

impl App {
    /// The subagents of this session, the latest first, to open one's work.
    pub(super) fn open_agents(&mut self) {
        let rows = agent_rows(&self.entries);
        if rows.is_empty() {
            self.error("no subagent has run in this session");
            return;
        }
        let mut screen = crate::picker::Screen::new(crate::picker::Kind::Agents, "Subagents");
        screen.set_rows(rows);
        self.picker.push(screen);
    }

    /// Keys while a subagent's work is open: ← and → go to the others, ↑ back to the transcript, ↓ to the list of
    /// them, and Esc twice stops this one while it works, once going back when it is done. Ctrl+C goes back too
    /// rather than stopping the turn, which a press meant for this view should not do.
    pub(super) fn on_view_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(call) = self.sub_view().map(|v| v.call.clone()) else {
            return;
        };
        let last_esc = self.last_esc.take();
        match key.code {
            KeyCode::Esc => {
                let now = tokio::time::Instant::now();
                if !self.subagent_runs(&call) {
                    self.close_sub_view();
                } else if last_esc.is_some_and(|t| now - t < FLASH) {
                    self.flash = None;
                    self.stop_subagent(call);
                } else {
                    self.last_esc = Some(now);
                    self.flash = Some(("Esc again stops this subagent".into(), now + FLASH));
                }
            }
            KeyCode::Char('q') | KeyCode::Up => self.close_sub_view(),
            KeyCode::Char('c') if ctrl => self.close_sub_view(),
            KeyCode::Char('o') if ctrl => self.expand_tools = !self.expand_tools,
            KeyCode::Char('t') if ctrl => self.toggle_thoughts(),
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
            // The keys bound to the latest work here too, as the bar that names them says.
            _ if crate::keys::current().action(&key) == Some(crate::keys::Action::ScrollBottom) => {
                self.jump_to_latest()
            }
            _ => {}
        }
    }

    /// Whether the subagent of `call` still works or waits to start, and so can be stopped.
    pub(super) fn subagent_runs(&self, call: &str) -> bool {
        self.entries.iter().any(|e| {
            matches!(e, Entry::Tool { id, subagent: true, status: ToolCallStatus::Pending | ToolCallStatus::InProgress, .. } if id == call)
        })
    }

    /// Asks the agent to stop the subagent of `call`; the turn and the other subagents go on, and its row ends as
    /// cancelled once the agent says so.
    pub(super) fn stop_subagent(&mut self, call: String) {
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
    pub(super) fn open_subagent(&mut self, call: String) {
        let Some(Entry::Tool { title, .. }) = self
            .entries
            .iter()
            .find(|e| e.is_subagent() && matches!(e, Entry::Tool { id, .. } if *id == call))
        else {
            return;
        };
        self.page = Page::Subagent(SubView {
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
    pub(super) fn fetch_subagent(&mut self) {
        let Some(v) = self.sub_view() else { return };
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
        let Page::Subagent(v) = &mut self.page else {
            return;
        };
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
    pub(super) fn subagent_working(&self) -> bool {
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
    pub(super) fn subagent_went_on(&mut self, call: &str) {
        if self.sub_view().is_some_and(|v| v.call == call) {
            self.fetch_subagent();
        }
    }

    /// Closes the subagent's work once its call is gone from the transcript, as after /new, /clear, opening
    /// another session or going back.
    pub(super) fn tidy_view(&mut self) {
        if self.jobs_of != self.session {
            self.jobs.clear();
            self.alarm = None;
            self.jobs_of = self.session.clone();
            self.fetch_jobs();
        }
        if self.job_view().is_some_and(|v| v.session != self.session) {
            self.close_job_view();
        }
        let Some(v) = self.sub_view() else { return };
        let there = self
            .entries
            .iter()
            .any(|e| matches!(e, Entry::Tool { id, .. } if *id == v.call));
        if v.session != self.session || !there {
            self.close_sub_view();
        }
    }

    pub(super) fn history_read(&mut self, call: String, r: Result<Value, RpcError>) {
        let Page::Subagent(v) = &mut self.page else {
            return;
        };
        if v.call != call {
            return;
        }
        v.fetching = false;
        match r.map(|mut v| {
            serde_json::from_value::<Vec<SessionUpdate>>(
                v.get_mut("updates")
                    .map(serde_json::Value::take)
                    .unwrap_or_default(),
            )
        }) {
            Ok(Ok(updates)) => {
                v.entries = entries_from(updates, &self.cwd);
                v.note = v.entries.is_empty().then(|| "nothing yet".into());
            }
            Ok(Err(e)) => v.note = Some(format!("cannot read its work: {e}")),
            Err(e) => v.note = Some(format!("cannot read its work: {}", error_text(&e))),
        }
        if std::mem::take(&mut v.again) {
            self.fetch_subagent();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            looks: false,
            about: String::new(),
            diff: None,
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
}
