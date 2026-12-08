//! The lists to choose from: models, providers, modes, sessions and the messages to go back to.

use super::*;

/// The rows of the list of branches: the sessions in `list` (a `session/list` answer) that come from the same
/// conversation as `current`, as a tree from the one they all come from, each branch under the session it was
/// branched from, the most recently changed first. A session whose origin was deleted starts a tree of its own.
pub(super) fn branch_rows(
    list: &Value,
    current: &str,
    now: chrono::DateTime<chrono::Local>,
) -> Vec<crate::picker::Row> {
    let sessions = list["sessions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let ids: HashSet<&str> = sessions
        .iter()
        .filter_map(|s| s["sessionId"].as_str())
        .collect();
    // The session each was branched from, when that one is still listed.
    fn origin<'a>(s: &'a Value, ids: &HashSet<&str>) -> Option<&'a str> {
        s.pointer("/_meta/codezal/branchOf")
            .and_then(Value::as_str)
            .filter(|o| ids.contains(o))
    }
    let by_id: HashMap<&str, &Value> = sessions
        .iter()
        .filter_map(|s| Some((s["sessionId"].as_str()?, s)))
        .collect();
    let Some(mut top) = by_id.get_key_value(current).map(|(k, _)| *k) else {
        return vec![];
    };
    // Bounded, so that sessions naming each other in a loop cannot hold it.
    for _ in 0..64 {
        match by_id.get(top).and_then(|s| origin(s, &ids)) {
            Some(o) => top = o,
            None => break,
        }
    }
    let mut rows = Vec::new();
    let mut stack = vec![(top, 0usize)];
    let mut seen = HashSet::new();
    while let Some((id, depth)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(s) = by_id.get(id) else {
            continue;
        };
        let when = s["updatedAt"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&chrono::Local));
        let title = s["title"].as_str().unwrap_or("(untitled)");
        let indent = if depth == 0 {
            String::new()
        } else {
            format!("{}└ ", "  ".repeat(depth - 1))
        };
        rows.push(crate::picker::Row {
            id: id.to_string(),
            title: format!("{indent}{title}"),
            detail: format!(
                "{:>3}",
                when.map(|t| crate::picker::age((now - t).num_seconds()))
                    .unwrap_or_default()
            ),
            group: String::new(),
            current: id == current,
            deletable: false,
            removes: false,
        });
        // The list comes most recent first; pushed in reverse, the most recent branch is shown first.
        let children: Vec<&str> = sessions
            .iter()
            .filter(|c| origin(c, &ids) == Some(id))
            .filter_map(|c| c["sessionId"].as_str())
            .collect();
        stack.extend(children.into_iter().rev().map(|c| (c, depth + 1)));
    }
    rows
}

/// The rows of the mode list: each mode's name, with what it does beside it, and `current` marked.
/// What a thinking level does, under its name.
fn thinking_detail(level: &str) -> &'static str {
    match level {
        "default" => "as the config says, or as the model does by default",
        "low" => "quick answers, little reasoning",
        "medium" => "some reasoning",
        "high" => "careful reasoning",
        "xhigh" => "more than high, where the model has it",
        "max" => "as much as the model can",
        _ => "",
    }
}

pub(super) fn mode_rows(
    modes: &[(String, String, String)],
    current: &str,
) -> Vec<crate::picker::Row> {
    modes
        .iter()
        .map(|(id, name, description)| crate::picker::Row {
            id: id.clone(),
            title: name.clone(),
            detail: description.clone(),
            group: String::new(),
            current: id == current,
            deletable: false,
            removes: false,
        })
        .collect()
}

pub(super) fn rewind_choice(id: &str, title: &str, detail: &str) -> crate::picker::Row {
    crate::picker::Row {
        id: id.into(),
        title: title.into(),
        detail: detail.into(),
        group: String::new(),
        current: false,
        deletable: false,
        removes: false,
    }
}

/// The model of a model value, which may name its provider first (`provider::model`).
pub fn model_label(value: &str) -> &str {
    value.split_once("::").map_or(value, |(_, m)| m)
}

pub(super) fn model_provider(value: &str) -> Option<&str> {
    value.split_once("::").map(|(p, _)| p)
}

impl App {
    /// Opens the model picker: of every connected provider, or of `provider` alone. It shows what the session
    /// already offers at once and fills in what the providers list when they answer.
    pub(super) fn open_models(&mut self, provider: Option<String>) {
        use crate::picker::{Kind, Row, Screen};
        let title = match &provider {
            Some(id) => format!("Models · {}", self.provider_name(id)),
            None => "Models".to_string(),
        };
        let mut screen = Screen::new(Kind::Model, title);
        screen.provider = provider.clone();
        if !self.peer.codezal {
            // Another agent lists its models only in the session's options, by its own names.
            let rows: Vec<Row> = self
                .models
                .iter()
                .map(|(value, name)| Row {
                    current: *value == self.model,
                    title: name.clone(),
                    group: String::new(),
                    detail: String::new(),
                    deletable: false,
                    removes: false,
                    id: value.clone(),
                })
                .collect();
            screen.set_rows(rows);
            self.picker.push(screen);
            return;
        }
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
                removes: false,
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
    pub(super) fn model_rows(&self, v: &Value) -> (Vec<crate::picker::Row>, Vec<String>) {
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
                    removes: false,
                });
            }
        }
        (rows, problems)
    }

    /// What the agent calls provider `id`.
    pub(super) fn provider_name(&self, id: &str) -> String {
        self.providers
            .iter()
            .find(|p| p["providerId"] == id)
            .and_then(|p| p["name"].as_str())
            .unwrap_or(id)
            .to_string()
    }

    pub(super) fn open_providers(&mut self) {
        let mut screen = crate::picker::Screen::new(crate::picker::Kind::Providers, "Providers");
        if !self.peer.codezal {
            // Only Codezal's agent has providers: they are the ones it listed last, and picking one goes back to
            // it. Started on another agent, it is asked for them on its own.
            screen.set_rows(self.provider_rows());
            if self.agent.providers.is_empty() {
                screen.loading = true;
                self.list_own_providers();
            }
            self.picker.push(screen);
            return;
        }
        self.picker.push(screen);
        self.list_providers();
    }

    pub(super) fn list_providers(&self) {
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client.request(method::PROVIDERS_REACHABLE, json!({})).await;
            let _ = tx.send(Done::Providers(r));
        });
    }

    pub(super) fn provider_rows(&self) -> Vec<crate::picker::Row> {
        // On another agent, none of Codezal's providers is the one in use.
        let (providers, own) = match self.peer.codezal {
            true => (&self.providers, true),
            false => (&self.agent.providers, false),
        };
        let mut rows: Vec<crate::picker::Row> = providers
            .iter()
            .filter_map(|p| {
                let id = p["providerId"].as_str()?.to_string();
                let var = p["envVar"].as_str();
                let removes = p["added"] == true;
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
                    current: own && p["active"].as_bool().unwrap_or(false),
                    deletable: p["key"] == "saved" || removes,
                    removes,
                    id,
                })
            })
            .collect();
        rows.push(add_provider::other_row());
        // Connected ones first, then the agents to switch to, then the rest; each group in its own order.
        rows.extend(self.agent.rows());
        rows.sort_by_key(|r| agents::group_order(&r.group));
        rows
    }

    /// Asks for provider `id`'s key.
    pub(super) fn open_key(&mut self, id: &str) {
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

    /// The thinking levels the agent offers, the one in use marked and chosen.
    pub(super) fn open_thinking(&mut self) {
        if self.thinkings.is_empty() {
            self.error("the agent offers no thinking levels to choose from");
            return;
        }
        let mut screen = crate::picker::Screen::new(crate::picker::Kind::Thinking, "Thinking");
        screen.set_rows(
            self.thinkings
                .iter()
                .map(|(value, name)| crate::picker::Row {
                    id: value.clone(),
                    title: name.clone(),
                    detail: thinking_detail(value).into(),
                    group: String::new(),
                    current: *value == self.thinking,
                    deletable: false,
                    removes: false,
                })
                .collect(),
        );
        self.picker.push(screen);
    }

    /// The list of the agent's modes, the one on marked and chosen.
    pub(super) fn open_modes(&mut self) {
        if self.modes.is_empty() {
            self.error("the agent offers no modes to choose from");
            return;
        }
        let mut screen = crate::picker::Screen::new(crate::picker::Kind::Mode, "Mode");
        screen.set_rows(mode_rows(&self.modes, &self.mode));
        self.picker.push(screen);
    }

    /// Opens the list of the session's messages to go back to.
    pub(super) fn open_rewind(&mut self) {
        let Some(sid) = self.session.clone() else {
            self.error("no session to go back in");
            return;
        };
        if self.busy() {
            self.error("stop the turn first (Esc), then go back");
            return;
        }
        if self.going_back() {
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

    /// Opens the list of the user's messages, to branch the conversation at one.
    pub(super) fn open_branch(&mut self) {
        let Some(sid) = self.session.clone() else {
            self.error("no session to branch");
            return;
        };
        if self.busy() {
            self.error("stop the turn first (Esc), then branch");
            return;
        }
        if self.going_back() {
            return;
        }
        self.picker.push(crate::picker::Screen::new(
            crate::picker::Kind::Branch,
            "Branch before a message",
        ));
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(method::SESSION_CHECKPOINTS, json!({"sessionId": sid}))
                .await;
            let _ = tx.send(Done::Checkpoints(r));
        });
    }

    /// Opens the list of the branches of this conversation: the sessions that come from the same one. Every
    /// folder's sessions are asked for, since a session opened from another folder has its branches there.
    pub(super) fn open_branches(&mut self) {
        if self.session.is_none() {
            self.error("no session open");
            return;
        }
        self.picker.push(crate::picker::Screen::new(
            crate::picker::Kind::Branches,
            "Branches of this conversation",
        ));
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client.request(method::SESSION_LIST, json!({})).await;
            let _ = tx.send(Done::Branches(r));
        });
    }

    /// The rows of the list to go back: the newest message first, with whether its files can be put back.
    pub(super) fn checkpoint_rows(v: &Value) -> Vec<crate::picker::Row> {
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
                    removes: false,
                })
            })
            .collect()
    }

    /// Opens the session picker, or switches the open one to another list: this folder's sessions, every
    /// folder's, or the archived ones.
    pub(super) fn open_sessions(&mut self, list: crate::picker::Listing) {
        let kind = crate::picker::Kind::Sessions { list };
        let screen = crate::picker::Screen::new(kind, list.title());
        match self.picker.last_mut() {
            Some(top) if matches!(top.kind, crate::picker::Kind::Sessions { .. }) => *top = screen,
            _ => self.picker.push(screen),
        }
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        let params = if list == crate::picker::Listing::Folder {
            json!({"cwd": self.cwd})
        } else {
            json!({})
        };
        tokio::spawn(async move {
            let r = client.request(method::SESSION_LIST, params).await;
            let _ = tx.send(Done::Listed(list, r));
        });
    }

    pub(super) fn session_rows(
        &self,
        v: &Value,
        list: crate::picker::Listing,
    ) -> Vec<crate::picker::Row> {
        let now = chrono::Local::now();
        let archived_list = list == crate::picker::Listing::Archived;
        let all = list != crate::picker::Listing::Folder;
        v["sessions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter(|s| {
                let archived = s.pointer("/_meta/codezal/archived") == Some(&Value::Bool(true));
                archived == archived_list
            })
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
                if s.pointer("/_meta/codezal/branchOf").is_some() {
                    detail = format!("branch  {detail}");
                }
                let current = self.session.as_deref() == Some(id.as_str());
                Some(crate::picker::Row {
                    current,
                    deletable: !current,
                    removes: false,
                    title: s["title"].as_str().unwrap_or("(untitled)").to_string(),
                    id,
                    detail,
                    group: group.to_string(),
                })
            })
            .collect()
    }

    /// Takes a session deleted or archived out of the session picker on screen. One archived goes only from the
    /// list it was archived from: Tab may have gone on to a list that holds it as it is now.
    pub(super) fn drop_session_row(
        &mut self,
        id: String,
        r: Result<Value, RpcError>,
        from: Option<crate::picker::Listing>,
    ) {
        let top = self.picker.last_mut().filter(|t| match (t.kind, from) {
            (crate::picker::Kind::Sessions { list }, Some(from)) => list == from,
            (crate::picker::Kind::Sessions { .. }, None) => true,
            _ => false,
        });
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

    /// Keys while a picker is open: the picker takes them all.
    pub(super) async fn on_picker_key(&mut self, key: KeyEvent) {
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
                if let Kind::Sessions { list } = kind {
                    self.open_sessions(list.next());
                }
            }
            Action::Archive(id) => {
                let Kind::Sessions { list } = kind else {
                    return;
                };
                let archived = list != crate::picker::Listing::Archived;
                let (client, tx) = (self.client.clone(), self.done_tx.clone());
                tokio::spawn(async move {
                    let r = client
                        .request(
                            method::SESSION_ARCHIVE,
                            json!({"sessionId": id, "archived": archived}),
                        )
                        .await;
                    let _ = tx.send(Done::Archived(id, list, r));
                });
            }
            Action::Delete(id) if kind == Kind::Jobs => self.stop_job(id),
            Action::Delete(_) if kind == Kind::Providers && !self.peer.codezal => {
                if let Some(top) = self.picker.last_mut() {
                    top.note = Some("go back to Codezal first, then press Ctrl+D there".into());
                }
            }
            Action::Delete(id)
                if kind == Kind::Providers && top.rows.iter().any(|r| r.id == id && r.removes) =>
            {
                // The session's model would be left naming a provider that is gone.
                if model_provider(&self.model) == Some(id.as_str()) {
                    if let Some(top) = self.picker.last_mut() {
                        top.note = Some("its model is in use; choose another model first".into());
                    }
                    return;
                }
                let (client, tx) = (self.client.clone(), self.done_tx.clone());
                tokio::spawn(async move {
                    let r = client
                        .request(method::PROVIDERS_REMOVE, json!({"providerId": id}))
                        .await;
                    let _ = tx.send(Done::Removed(id, r));
                });
            }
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
            Action::NewKey(id) if id == crate::picker::OTHER_ROW => self.pick_other(),
            Action::NewKey(id) if !self.peer.codezal => self.switch_then(agents::Then::Key(id)),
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
            Action::Submit(text) if matches!(kind, Kind::Field(_)) => {
                if let Kind::Field(step) = kind {
                    self.other_submit(step, text);
                }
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
                Kind::Thinking => {
                    self.picker.clear();
                    if id != self.thinking {
                        self.set_thinking(id).await;
                    }
                }
                Kind::Agents => {
                    self.picker.clear();
                    self.open_subagent(id);
                }
                // The alarm has no output to see; Ctrl+D takes it back.
                Kind::Jobs if id == crate::jobs::ALARM_ROW => {}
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
                Kind::Providers if id.starts_with(crate::picker::AGENT_ROW) => {
                    self.switch_agent(&id)
                }
                Kind::Providers if id == crate::picker::OTHER_ROW => self.pick_other(),
                Kind::Api => self.other_api(id),
                Kind::Field(_) => {}
                Kind::Providers => {
                    let connected = top.selected_row().is_some_and(|r| r.group == "Connected");
                    if !self.peer.codezal {
                        self.switch_then(match connected {
                            true => agents::Then::Models(id),
                            false => agents::Then::Key(id),
                        });
                    } else if connected {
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
                Kind::Branch => {
                    if let Ok(index) = id.parse::<usize>() {
                        self.fork(index);
                    }
                }
                Kind::Branches => {
                    self.picker.clear();
                    if self.session.as_deref() != Some(id.as_str()) {
                        self.load(id);
                    }
                }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::session::modes_from;

    #[test]
    fn the_branches_are_the_sessions_from_the_same_conversation_as_a_tree() {
        let s = |id: &str, title: &str, from: Option<&str>| {
            let mut v =
                json!({"sessionId": id, "title": title, "updatedAt": "2026-12-05T10:00:00Z"});
            if let Some(from) = from {
                v["_meta"] = json!({"codezal": {"branchOf": from}});
            }
            v
        };
        // Most recently changed first, as `session/list` gives them; `gone` was deleted.
        let list = json!({"sessions": [
            s("c2", "late branch", Some("a")),
            s("other", "unrelated", None),
            s("b1", "branch of a branch", Some("c1")),
            s("c1", "early branch", Some("a")),
            s("a", "start", None),
            s("orphan", "origin deleted", Some("gone")),
        ]});
        let now = chrono::Local::now();
        let rows = branch_rows(&list, "b1", now);
        let shown: Vec<(&str, &str, bool)> = rows
            .iter()
            .map(|r| (r.id.as_str(), r.title.as_str(), r.current))
            .collect();
        assert_eq!(
            shown,
            [
                ("a", "start", false),
                ("c2", "└ late branch", false),
                ("c1", "└ early branch", false),
                ("b1", "  └ branch of a branch", true),
            ]
        );
        assert_eq!(branch_rows(&list, "orphan", now).len(), 1);
        assert!(branch_rows(&list, "not listed", now).is_empty());
        // Sessions naming each other in a loop are each shown once.
        let looped = json!({"sessions": [s("x", "x", Some("y")), s("y", "y", Some("x"))]});
        assert!(branch_rows(&looped, "x", now).len() <= 2);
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
}
