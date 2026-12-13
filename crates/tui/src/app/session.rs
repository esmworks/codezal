//! Opening, switching and closing sessions, sending prompts, modes, and going back and forth in a session.

use super::*;

/// The mode to switch a new session to: the one chosen before, when there was one and the session did not start
/// in it.
pub(super) fn mode_to_keep<'a>(before: &'a str, now: &str) -> Option<&'a str> {
    (!before.is_empty() && before != now).then_some(before)
}

/// The session to go back to when `failed` did not open: the one left for it, unless another was chosen since
/// (`now` is no longer `failed`), since that later choice is the one to keep.
pub(super) fn back_to(back: Option<Previous>, failed: &str, now: Option<&str>) -> Option<Previous> {
    back.filter(|_| now == Some(failed))
}

/// The session left by /clear or by opening another, unless there was none or it is the one now open (opening
/// the same session again). It is closed once the other has opened, and gone back to if that fails.
pub(super) fn session_left(leaving: Option<String>, now: Option<&str>) -> Option<String> {
    leaving.filter(|id| Some(id.as_str()) != now)
}

/// The modes a session state offers, as id, name and description; None when it names none. A mode without a name
/// goes by its id.
pub(super) fn modes_from(v: &Value) -> Option<Vec<(String, String, String)>> {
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

impl App {
    pub(super) fn apply_state(&mut self, v: &Value) {
        if let Some(m) = v.pointer("/modes/currentModeId").and_then(Value::as_str) {
            self.mode = m.into();
        }
        if let Some(modes) = modes_from(v) {
            self.modes = modes;
        }
        if let Some(opts) = v.get("configOptions").and_then(Value::as_array) {
            for o in opts {
                if o.get("id").and_then(Value::as_str) == Some("thinking") {
                    if let Some(t) = o.get("currentValue").and_then(Value::as_str) {
                        self.thinking = t.into();
                    }
                    if let Some(list) = o.get("options").and_then(Value::as_array) {
                        self.thinkings = list
                            .iter()
                            .filter_map(|l| {
                                let value = l.get("value")?.as_str()?.to_string();
                                let name = l
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or(&value)
                                    .to_string();
                                Some((value, name))
                            })
                            .collect();
                    }
                }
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
        if let Some(status) = v.pointer("/_meta/codezal") {
            self.take_status(status);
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
    pub(super) async fn new_session(&mut self) -> bool {
        match self
            .client
            .request(
                method::SESSION_NEW,
                json!({"cwd": self.cwd, "mcpServers": []}),
            )
            .await
        {
            Ok(v) => {
                self.session = v
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.title = None;
                self.context = None;
                self.cost = None;
                self.worktrees.fresh = true;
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
                self.error(format!("cannot start a session: {}", self.failure_text(&e)));
                false
            }
        }
    }

    /// Asks the agent to close session `id`: its MCP servers stop, and it stays saved for `/sessions`. A close
    /// that fails only leaves it open, so nothing waits for the answer.
    pub(super) fn close_session(&self, id: String) {
        let client = self.client.clone();
        tokio::spawn(async move {
            let _ = client
                .request(method::SESSION_CLOSE, json!({"sessionId": id}))
                .await;
        });
    }

    pub(super) async fn set_model(&mut self, model: String) {
        if self.set_option("model", &model).await {
            self.info(format!("model: {}", model_label(&self.model)));
        }
    }

    pub(super) async fn rename(&mut self, title: String) {
        if title.is_empty() {
            self.error("usage: /rename <title>");
            return;
        }
        let Some(sid) = self.session.clone() else {
            self.error("no session to name");
            return;
        };
        match self
            .client
            .request(
                method::SESSION_RENAME,
                json!({"sessionId": sid, "title": title}),
            )
            .await
        {
            Ok(_) => {
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                self.info(format!("session named: {title}"));
                self.title = Some(title);
            }
            Err(e) => self.error(error_text(&e)),
        }
    }

    /// Writes the conversation as Markdown to `path` (from the working folder, or the home folder with `~/`), or to
    /// a new file named after the session there. A file already there is left as it is: a name typed by mistake
    /// should not cost the file it names.
    pub(super) fn export(&mut self, path: &str) {
        use std::io::Write;
        let title = self
            .title
            .clone()
            .unwrap_or_else(|| "Codezal session".into());
        let dir = std::path::Path::new(&self.cwd);
        let home = ["HOME", "USERPROFILE"]
            .iter()
            .find_map(|v| std::env::var_os(v).filter(|h| !h.is_empty()));
        let target = match (path, path.strip_prefix("~/"), home) {
            ("", _, _) => crate::export::default_path(dir, &title),
            (_, Some(rest), Some(home)) => std::path::Path::new(&home).join(rest),
            _ => dir.join(path),
        };
        let text = crate::export::markdown(&self.entries, &title);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        match written {
            Ok(()) => self.info(format!("saved to {}", target.display())),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => self.error(format!(
                "{} is there already; give another name",
                target.display()
            )),
            Err(e) => self.error(format!("cannot write {}: {e}", target.display())),
        }
    }

    /// Sets how hard the model thinks in this session; `default` leaves it to the config or the model.
    pub(super) async fn set_thinking(&mut self, level: String) {
        if !self.thinkings.is_empty() && !self.thinkings.iter().any(|(v, _)| *v == level) {
            let levels: Vec<&str> = self.thinkings.iter().map(|(v, _)| v.as_str()).collect();
            self.error(format!(
                "unknown thinking level {level}; use {}",
                levels.join(", ")
            ));
            return;
        }
        if self.set_option("thinking", &level).await {
            self.info(format!("thinking: {}", self.thinking));
        }
    }

    /// Sets one of the agent's session options, and takes the state it answers with.
    async fn set_option(&mut self, id: &str, value: &str) -> bool {
        let Some(sid) = self.session.clone() else {
            return false;
        };
        match self
            .client
            .request(
                method::SESSION_SET_CONFIG_OPTION,
                json!({"sessionId": sid, "configId": id, "value": value}),
            )
            .await
        {
            Ok(v) => {
                self.apply_state(&v);
                true
            }
            Err(e) => {
                self.error(error_text(&e));
                false
            }
        }
    }

    /// Opens session `id` in the mode the one before was in, since the agent opens every session in the default
    /// mode; then closes the one left, whose MCP servers would otherwise keep running. Both wait until it opened,
    /// so a session that fails to open leaves the one before as it was.
    pub(super) fn load(&mut self, id: String) {
        self.leave_worktree();
        self.worktrees.fresh = false;
        let leaving = self.session.clone();
        let mode = self.mode.clone();
        let banner = self.banner();
        let entries = std::mem::replace(&mut self.entries, vec![banner]);
        self.forget_turns();
        self.forget_shell();
        let title = self.title.take();
        // What to show again if `id` does not open: the session left stays open in the agent until then.
        let back =
            session_left(leaving.clone(), Some(&id)).map(|id| Previous { id, entries, title });
        self.pending = None;
        self.session = Some(id.clone());
        self.scroll_up.set(0);
        let (client, tx, cwd) = (self.client.clone(), self.done_tx.clone(), self.cwd.clone());
        tokio::spawn(async move {
            // A chat whose worktree still holds its work goes on there, where its tools ran.
            let worktree = super::worktree::kept_cwd(&client, &id).await;
            let cwd = worktree.clone().unwrap_or(cwd);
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
                        Ok(_) => {
                            // Recorded even when the answer had no modes, so the mode just set shows as current.
                            if let Some(state) = v.as_object_mut() {
                                let modes = state.entry("modes").or_insert_with(|| json!({}));
                                if modes.is_null() {
                                    *modes = json!({});
                                }
                                if let Some(modes) = modes.as_object_mut() {
                                    modes.insert("currentModeId".into(), json!(mode));
                                }
                            }
                        }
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
                worktree,
            });
        });
    }

    pub(super) fn send_prompt(&mut self, text: String) {
        let Some(sid) = self.session.clone() else {
            self.error("no session; use /new");
            return;
        };
        self.sent = Some((text.clone(), self.entries.len()));
        // The turn takes any news the agent told of before its first model call.
        self.wake_pending = None;
        self.time_turn(self.entries.len());
        self.entries.push(Entry::User(text.clone()));
        self.turn = Turn::Running;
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
    pub(super) fn queue(&mut self) {
        let text = self.composer.input.trim().to_string();
        if text.is_empty() || self.going_back() {
            return;
        }
        if text.starts_with('/') || text.starts_with('!') {
            self.error("a command cannot wait for the turn; stop it with Esc first");
            return;
        }
        let text = self.composer.pastes.expand(&text);
        self.composer.clear();
        self.composer.history.add(&text);
        self.queued.push(text);
    }

    /// When a turn ends: the next waiting message is sent, unless the turn was stopped or failed; then they all go
    /// back into the input, to be sent or changed by hand.
    pub(super) fn after_turn(&mut self, stopped: bool) {
        // The turn may have started a command in the background, or one may have ended, or set an alarm.
        self.fetch_jobs();
        if stopped {
            // The person stopped the agent: news waits for their next message rather than start it again.
            self.wake_pending = None;
        }
        if self.queued.is_empty() {
            self.wake_if_pending();
            return;
        }
        if stopped {
            let mut back = std::mem::take(&mut self.queued);
            if !self.composer.input.trim().is_empty() {
                back.push(
                    self.composer
                        .pastes
                        .expand(&std::mem::take(&mut self.composer.input)),
                );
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
    pub(super) fn refused(&mut self, text: String, at: usize) {
        if matches!(self.entries.get(at), Some(Entry::User(t)) if *t == text) {
            self.entries.remove(at);
            self.forget_turn(at);
        }
        let input = self
            .composer
            .pastes
            .expand(&std::mem::take(&mut self.composer.input));
        let joined = if input.trim().is_empty() {
            text
        } else {
            format!("{text}\n{input}")
        };
        self.set_input(joined);
    }

    pub(super) fn steer_failed(&mut self, text: String, at: usize, e: &RpcError) {
        // The place it was shown at, unless the transcript was cleared or replaced since.
        if matches!(self.entries.get(at), Some(Entry::User(t)) if *t == text) {
            self.entries.remove(at);
            self.forget_turn(at);
        }
        if self.busy() {
            self.queued.insert(0, text);
            self.info(format!(
                "not added to the turn ({}); it is sent when the turn ends",
                error_text(e)
            ));
            return;
        }
        let input = self
            .composer
            .pastes
            .expand(&std::mem::take(&mut self.composer.input));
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

    /// A message as it is sent: its text with the labels as typed, then the picture of each label it holds.
    /// The message as the agent gets it: what the user's own commands printed since the last one, the text, and
    /// its pictures.
    pub(super) fn prompt(&mut self, text: String) -> Vec<ContentBlock> {
        let mut pictures = self.composer.images.blocks(&text);
        if !self.peer.images && !pictures.is_empty() {
            pictures.clear();
            self.info(format!(
                "{} takes no pictures; the message is sent without them",
                self.peer.title
            ));
        }
        std::mem::take(&mut self.shell_context)
            .into_iter()
            .map(ContentBlock::text)
            .chain(std::iter::once(ContentBlock::text(text)))
            .chain(pictures)
            .collect()
    }

    pub(super) fn steer(&mut self, text: String) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        if !self.peer.steering {
            // Kept for when the turn ends, as Tab does, rather than sent to be refused.
            self.queued.push(text);
            self.info(format!(
                "{} takes no messages during a turn; it is sent when the turn ends",
                self.peer.title
            ));
            return;
        }
        let at = self.entries.len();
        self.time_turn(at);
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

    pub(super) async fn set_mode(&mut self, id: String) {
        match self.request_mode(id).await {
            Ok(()) => self.info(format!("mode: {}", self.mode)),
            Err(e) => self.error(e),
        }
    }

    /// Switches the session to mode `id` without a word in the transcript.
    pub(super) async fn request_mode(&mut self, id: String) -> Result<(), String> {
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
    pub(super) async fn next_mode(&mut self) {
        if self.modes.is_empty() {
            self.error("the agent offers no modes to choose from");
            return;
        }
        let at = self.modes.iter().position(|(id, ..)| *id == self.mode);
        let next = self
            .modes
            .get(at.map_or(0, |i| (i + 1) % self.modes.len()))
            .map(|mode| mode.0.clone());
        if let Some(next) = next {
            self.set_mode(next).await;
        }
    }

    /// Whether the turn that just ended gave a plan in plan mode: an answer since the last message that holds
    /// one between `<proposed_plan>` lines.
    pub(super) fn plan_proposed(&self) -> bool {
        // Another agent may have a mode of that name, with plans of its own making.
        self.peer.codezal
            && self.mode == PLAN
            && self
                .entries
                .iter()
                .rev()
                .take_while(|e| !e.starts_turn())
                .any(|e| matches!(e, Entry::Agent(t) if t.contains("<proposed_plan>")))
    }

    /// Asks whether to carry the plan out: in the mode the session was in before planning (marked), in another,
    /// or not yet.
    pub(super) fn offer_plan(&mut self) {
        let before = self
            .before_plan
            .clone()
            .filter(|m| m != PLAN)
            .unwrap_or_else(|| "ask".to_string());
        let mut screen =
            crate::picker::Screen::new(crate::picker::Kind::Plan, "Carry out the plan?");
        let rows = [
            ("ask", "Yes, asking before changes", "ask mode"),
            ("auto", "Yes, asking only about risky steps", "auto mode"),
            (
                "sandbox",
                "Yes, with commands in the sandbox",
                "sandbox mode",
            ),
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
                    removes: false,
                })
                .collect(),
        );
        self.picker.push(screen);
        self.notify(crate::notify::Reason::Question(
            "carry out the plan?".into(),
        ));
    }

    /// Goes back to the message at `index`, with its files or without. The agent sends the history anew before
    /// it answers, so the transcript is cleared first.
    pub(super) fn rewind(&mut self, index: usize, files: bool) {
        self.picker.clear();
        let Some(sid) = self.session.clone() else {
            return;
        };
        self.entries = vec![self.banner()];
        self.forget_turns();
        self.pending = None;
        self.scroll_up.set(0);
        self.turn = Turn::GoingBack;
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
    pub(super) fn rewound(&mut self, back: bool, r: Result<Value, RpcError>) {
        match r {
            Ok(v) => {
                let files = v.get("paths").and_then(Value::as_array).map_or(0, Vec::len);
                let files = match files {
                    0 => "no file changed".to_string(),
                    1 => "1 file changed".to_string(),
                    n => format!("{n} files changed"),
                };
                if back {
                    // What was typed while waiting stays; the message gone back to goes in only an empty input.
                    let text = v.get("text").and_then(Value::as_str).unwrap_or_default();
                    let put_back = self.composer.input.trim().is_empty() && !text.is_empty();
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
                // News told while going back; after a failure the session is opened again first, and the news
                // waits for the next message, since a turn would keep it from opening.
                self.wake_if_pending();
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

    /// Branches the conversation at the user's message at `index`; the branch opens once it is made.
    pub(super) fn fork(&mut self, index: usize) {
        self.picker.clear();
        let Some(sid) = self.session.clone() else {
            return;
        };
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_FORK,
                    json!({"sessionId": sid, "index": index}),
                )
                .await;
            let _ = tx.send(Done::Forked(r));
        });
    }

    /// Opens the branch just made, with the message branched at in an empty input to send again or change.
    pub(super) fn forked(&mut self, r: Result<Value, RpcError>) {
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                self.error(format!("cannot branch: {}", error_text(&e)));
                return;
            }
        };
        let Some(id) = v.get("sessionId").and_then(Value::as_str) else {
            self.error("cannot branch: the agent named no session");
            return;
        };
        let text = v.get("text").and_then(Value::as_str).unwrap_or_default();
        let put_back = self.composer.input.trim().is_empty() && !text.is_empty();
        if put_back {
            self.set_input(text.to_string());
        }
        self.load(id.to_string());
        let note = if put_back {
            "a branch from before that message · it is in the input · /branches goes back"
        } else {
            "a branch from before that message · /branches goes back"
        };
        self.flash = Some((note.into(), tokio::time::Instant::now() + FLASH));
    }

    /// Undoes the last rewind, if nothing was sent since.
    pub(super) fn redo(&mut self) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        if self.busy() {
            self.error("stop the turn first (Esc)");
            return;
        }
        if self.going_back() {
            return;
        }
        self.entries = vec![self.banner()];
        self.forget_turns();
        self.pending = None;
        self.scroll_up.set(0);
        self.turn = Turn::GoingBack;
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(method::SESSION_REDO, json!({"sessionId": sid}))
                .await;
            let _ = tx.send(Done::Rewound(false, r));
        });
    }

    /// Whether a turn runs.
    pub fn busy(&self) -> bool {
        self.turn == Turn::Running
    }

    pub(super) fn going_back(&self) -> bool {
        self.turn == Turn::GoingBack
    }

    /// The running turn ended, was stopped, or the agent is gone.
    pub(super) fn turn_ended(&mut self) {
        if self.turn == Turn::Running {
            self.turn = Turn::Idle;
        }
        let from = std::mem::take(&mut self.turn_from);
        self.turn_took.extend(split_times(&from, Instant::now()));
    }

    /// Starts timing the turn of the message about to be shown at `at`. A message sent while a turn runs starts a
    /// turn of its own in the transcript; the times are split when the turn ends, so one the agent did not take
    /// leaves the time before it whole.
    pub(super) fn time_turn(&mut self, at: usize) {
        if self.turn_from.is_empty() {
            self.turn_out = 0;
        }
        self.turn_from.push((at, Instant::now()));
    }

    /// When the running turn started, if this TUI started it.
    pub fn turn_started(&self) -> Option<Instant> {
        self.turn_from.first().map(|(_, at)| *at)
    }

    /// The message at `at` left the transcript: its time goes, and the turns after it move up one place.
    pub(super) fn forget_turn(&mut self, at: usize) {
        self.turn_took = std::mem::take(&mut self.turn_took)
            .into_iter()
            .filter_map(|(i, took)| moved_up(i, at).map(|i| (i, took)))
            .collect();
        self.turn_from = std::mem::take(&mut self.turn_from)
            .into_iter()
            .filter_map(|(i, from)| moved_up(i, at).map(|i| (i, from)))
            .collect();
    }

    /// The transcript was replaced: the times kept were of the entries before.
    pub(super) fn forget_turns(&mut self) {
        self.turn_took.clear();
        self.turn_from.clear();
    }

    /// The answer to going back or redoing came.
    pub(super) fn went_back(&mut self) {
        if self.turn == Turn::GoingBack {
            self.turn = Turn::Idle;
        }
    }

    pub(super) fn stop(&mut self) {
        if let (true, Some(s)) = (self.busy(), &self.session) {
            self.client.cancel(s);
        }
    }
}

/// How long each message of a turn that ended at `end` ran: until the next one was sent, the last until the end.
fn split_times(from: &[(usize, Instant)], end: Instant) -> Vec<(usize, Duration)> {
    from.iter()
        .enumerate()
        .map(|(n, &(at, start))| {
            let until = from.get(n + 1).map_or(end, |&(_, next)| next);
            (at, until.saturating_duration_since(start))
        })
        .collect()
}

/// Where the entry at `i` is once the one at `at` is taken out; none for that one.
fn moved_up(i: usize, at: usize) -> Option<usize> {
    match i.cmp(&at) {
        std::cmp::Ordering::Less => Some(i),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(i - 1),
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
    fn a_session_that_does_not_open_goes_back_to_the_one_before() {
        let before = || {
            Some(Previous {
                id: "old".into(),
                entries: vec![Entry::Banner(None), Entry::User("hi".into())],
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
    fn a_message_taken_out_moves_the_turns_after_it_up() {
        assert_eq!(moved_up(3, 5), Some(3));
        assert_eq!(moved_up(5, 5), None);
        assert_eq!(moved_up(8, 5), Some(7));
    }

    #[test]
    fn a_turn_with_a_message_sent_while_it_ran_is_timed_in_two() {
        let t = Instant::now();
        let s = Duration::from_secs;
        assert_eq!(
            split_times(&[(1, t), (5, t + s(30))], t + s(100)),
            [(1, s(30)), (5, s(70))]
        );
        assert_eq!(split_times(&[(1, t)], t + s(9)), [(1, s(9))]);
    }
}
