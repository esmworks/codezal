//! The lists to choose from: models, providers, modes, sessions and the messages to go back to.

use super::*;

/// The rows of the mode list: each mode's name, with what it does beside it, and `current` marked.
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
        self.picker.push(crate::picker::Screen::new(
            crate::picker::Kind::Providers,
            "Providers",
        ));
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
                })
            })
            .collect()
    }

    /// Opens the session picker, or switches the open one between this folder and all of them.
    pub(super) fn open_sessions(&mut self, all: bool) {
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

    pub(super) fn session_rows(&self, v: &Value, all: bool) -> Vec<crate::picker::Row> {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::session::modes_from;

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
