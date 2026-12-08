//! `/providers` › Other: adding a provider at an address of the person's, OpenAI or Anthropic compatible. Its kind
//! of API, its address, its name and its key are asked one after the other; Codezal's agent then asks it for its
//! models and keeps it only when it answers, with its key in the same file as any other typed key.

use super::*;
use crate::picker::{Kind, Row, Screen, Step, OTHER_ROW};

/// The `/providers` row that starts it.
pub(super) fn other_row() -> Row {
    Row {
        id: OTHER_ROW.to_string(),
        title: "Other".to_string(),
        detail: "your own address, OpenAI or Anthropic compatible".to_string(),
        group: "Not connected".to_string(),
        current: false,
        deletable: false,
        removes: false,
    }
}

impl App {
    /// The first step: which API it speaks.
    pub(super) fn open_other(&mut self) {
        let mut screen = Screen::new(Kind::Api, "Other provider");
        let row = |id: &str, title: &str, detail: &str| Row {
            id: id.to_string(),
            title: title.to_string(),
            detail: detail.to_string(),
            group: String::new(),
            current: false,
            deletable: false,
            removes: false,
        };
        screen.set_rows(vec![
            row(
                "openai",
                "OpenAI compatible",
                "chat completions: vLLM, Ollama, LM Studio, gateways",
            ),
            row("anthropic", "Anthropic compatible", "the messages API"),
        ]);
        self.picker.push(screen);
    }

    /// The kind of API `api` was picked: its address is next.
    pub(super) fn other_api(&mut self, api: String) {
        let example = match api.as_str() {
            "anthropic" => "https://gateway.example.com",
            _ => "http://localhost:11434/v1",
        };
        self.picker.push(Screen::field(
            Step::Address,
            &api,
            "",
            vec![
                "The address of its API, the part before /chat or /messages,".into(),
                format!("such as {example}."),
            ],
        ));
    }

    /// A step of `/providers` › Other was filled in with `text`.
    pub(super) fn other_submit(&mut self, step: Step, text: String) {
        let Some(top) = self.picker.last_mut() else {
            return;
        };
        let api = top.provider.clone().unwrap_or_default();
        match step {
            Step::Address => {
                if !(text.starts_with("https://") || text.starts_with("http://")) {
                    top.note = Some("the address starts with https:// or http://".into());
                    return;
                }
                // Its host is a name to start from.
                let host = text
                    .split("://")
                    .nth(1)
                    .and_then(|r| r.split(['/', ':']).next())
                    .unwrap_or_default()
                    .to_string();
                self.picker.push(Screen::field(
                    Step::Name,
                    &api,
                    &host,
                    vec!["The name the provider and model lists give it.".into()],
                ));
            }
            Step::Name => {
                self.picker.push(Screen::field(
                    Step::Key,
                    &api,
                    "",
                    vec![
                        "Its API key, if it asks for one; a local server often needs none.".into(),
                        "It is checked with the provider, which must answer with its models,"
                            .into(),
                        "before anything is kept.".into(),
                    ],
                ));
            }
            Step::Key => {
                let typed = |step: Step| {
                    self.picker
                        .iter()
                        .rev()
                        .find(|s| s.kind == Kind::Field(step))
                        .map(|s| s.secret.trim().to_string())
                        .unwrap_or_default()
                };
                let (address, name) = (typed(Step::Address), typed(Step::Name));
                let mut params = json!({"name": name, "apiType": api, "baseUrl": address});
                if !text.is_empty() {
                    if let Some(map) = params.as_object_mut() {
                        map.insert("apiKey".to_string(), json!(text));
                    }
                }
                if let Some(top) = self.picker.last_mut() {
                    top.loading = true;
                    top.note = None;
                    top.info = Some(format!("asking {address} for its models…"));
                }
                let (client, tx) = (self.client.clone(), self.done_tx.clone());
                tokio::spawn(async move {
                    let r = client.request(method::PROVIDERS_ADD, params).await;
                    let _ = tx.send(Done::Added(r));
                });
            }
        }
    }

    /// Codezal's agent added the provider, or did not.
    pub(super) fn added(&mut self, r: Result<Value, RpcError>) {
        let at = self
            .picker
            .iter()
            .rposition(|s| s.kind == Kind::Field(Step::Key));
        let why = |e: &RpcError| {
            e.data
                .as_ref()
                .and_then(|d| d["details"].as_str())
                .map_or_else(|| error_text(e), str::to_string)
        };
        let Some(at) = at else {
            // The steps were closed while it was asked: the answer still counts.
            match r {
                Ok(v) => self.info(format!(
                    "{} was added",
                    v.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("the provider")
                )),
                Err(e) => self.error(why(&e)),
            }
            self.list_providers();
            return;
        };
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                if let Some(s) = self.picker.get_mut(at) {
                    s.loading = false;
                    s.info = None;
                    s.note = Some(why(&e));
                }
                return;
            }
        };
        let id = v
            .get("providerId")
            .and_then(|p| p.as_str())
            .unwrap_or_default()
            .to_string();
        let name = v
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or(&id)
            .to_string();
        // The steps go; the provider's models take their place, over the provider list.
        let first = self
            .picker
            .iter()
            .position(|s| s.kind == Kind::Api)
            .unwrap_or(at);
        self.picker.truncate(first);
        self.providers
            .push(json!({"providerId": id, "name": name, "key": "saved"}));
        self.list_providers();
        let mut screen = Screen::new(Kind::Model, format!("Models · {name}"));
        screen.provider = Some(id);
        let wrapped = json!({"providers": [{"name": name, "models": v.get("models").cloned().unwrap_or_default()}]});
        screen.set_rows(self.model_rows(&wrapped).0);
        screen.info = Some(match v.get("warning").and_then(|w| w.as_str()) {
            Some(w) => w.to_string(),
            None => format!("{name} added · choose a model"),
        });
        self.picker.push(screen);
    }
}
