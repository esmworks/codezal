//! Codezal's agent.
//!
//! [`Engine`] holds what all sessions share (settings, the session store, provider configuration, the process
//! reaper). [`session::Session`] runs turns. [`server`] speaks ACP over a pair of byte streams and is the only
//! way clients reach the engine, the TUI included.

pub mod added_providers;
pub mod agents;
pub mod auth;
pub mod catalog;
pub mod commands;
pub mod compact;
pub mod config;
pub mod connect;
pub mod convert;
pub mod folders;
pub mod hooks;
pub mod mcp_auth;
pub mod mcp_clients;
pub mod mcp_file;
pub mod memory;
pub mod memory_mcp;
mod old_output;
pub mod permissions;
pub mod pictures;
pub mod prices;
pub mod project_mcp;
pub mod prompt;
pub mod question;
pub mod quota;
pub mod server;
pub mod session;
pub mod skills;
pub mod snapshot;
pub mod subagent;
pub mod update;
pub mod usage;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use codezal_exec::Reaper;
use codezal_protocol::RpcError;
use codezal_providers::models::ModelInfo;
use codezal_providers::{make_provider, ApiType, Provider, ProviderConfig};
use codezal_store::Store;

pub use config::{Config, ProviderEntry};
pub use session::Session;

/// How the model's questions reach the person, as the client said in `initialize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asking {
    /// With `_codezal/session/question`: choices with descriptions, several at once, the person's own words.
    Questions,
    /// One choice per question, as the options of `session/request_permission`, which every client shows.
    Permission,
    /// No one: the client runs unattended (`_meta.codezal.interactive: false`), so the model decides itself.
    Nobody,
}

/// What the engine needs from the client: notifications, permission questions and the model's questions.
#[async_trait::async_trait]
pub trait Client: Send + Sync {
    fn notify(&self, n: codezal_protocol::SessionNotification);
    async fn request_permission(
        &self,
        req: codezal_protocol::RequestPermissionRequest,
    ) -> Result<codezal_protocol::RequestPermissionResponse, RpcError>;
    /// How the model's questions can be put to the person.
    fn asking(&self) -> Asking {
        Asking::Permission
    }
    /// Whether the client starts a turn when told that an idle session has news ([`Client::wakeup`]); only then
    /// may the model set an alarm.
    fn wakes(&self) -> bool {
        false
    }
    /// Whether the client shows pictures a reply puts in Markdown (`![…](path)`), so the model is told it may.
    fn shows_pictures(&self) -> bool {
        false
    }
    /// Tells the client that session `session_id`, with no turn running, has news for the model; it answers with
    /// `_codezal/session/wake` when it can take a turn.
    fn wakeup(&self, _session_id: &str) {}
    /// Puts the model's questions to the person; only called when [`Client::asking`] says
    /// [`Asking::Questions`].
    async fn question(
        &self,
        _req: codezal_protocol::QuestionRequest,
    ) -> Result<codezal_protocol::QuestionResponse, RpcError> {
        Err(RpcError::method_not_found(
            codezal_protocol::method::SESSION_QUESTION,
        ))
    }
}

#[derive(Default)]
struct Providers {
    /// Set by the client with `providers/set`, by id.
    from_client: BTreeMap<String, ProviderConfig>,
    /// Id of the client provider in use: the one set last.
    active: Option<String>,
    /// Model named with the active client provider (`_meta.model`), or picked last in this run.
    model: Option<String>,
    /// Keys typed into a client in this run, by provider id.
    logged_in: BTreeMap<String, ProviderConfig>,
    /// Providers whose saved key was removed in this run.
    logged_out: BTreeSet<String>,
    /// What each provider's endpoint listed in this run.
    listed: BTreeMap<String, Vec<ModelInfo>>,
    /// Providers a client added in this run (`_codezal/providers/add`), after the config's.
    added: Vec<ProviderEntry>,
    /// Providers of the config a client removed in this run (`_codezal/providers/remove`): left out, though one
    /// added again under the same id is offered.
    removed: BTreeSet<String>,
}

impl Providers {
    /// Provider `id`: the one added in this run, else the config's unless it was removed.
    fn entry<'a>(&'a self, config: &'a Config, id: &str) -> Option<&'a ProviderEntry> {
        self.added.iter().find(|e| e.id == id).or_else(|| {
            config
                .providers
                .iter()
                .find(|e| e.id == id && !self.removed.contains(id))
        })
    }
}

/// Separates a provider from a model in a model value: `opencode-go::glm-5.4`. Model ids hold `/` and `:`
/// (`anthropic/claude-x:free`), so neither can be the separator.
pub const MODEL_SEPARATOR: &str = "::";

/// The provider and the model of a value naming both.
pub fn split_model(value: &str) -> Option<(&str, &str)> {
    let (p, m) = value.split_once(MODEL_SEPARATOR)?;
    (!p.is_empty() && !m.is_empty()).then_some((p, m))
}

pub fn qualify(provider: &str, model: &str) -> String {
    format!("{provider}{MODEL_SEPARATOR}{model}")
}

pub struct Engine {
    pub config: Config,
    pub store: Store,
    pub http: reqwest::Client,
    pub reaper: Option<Arc<Reaper>>,
    /// Environment handed to commands, with secrets removed.
    pub env: Vec<(String, String)>,
    /// What models cost, read once when the engine starts.
    pub prices: prices::Prices,
    providers: RwLock<Providers>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

impl Engine {
    pub fn new(config: Config, reaper: Option<Arc<Reaper>>) -> anyhow::Result<Arc<Engine>> {
        let store = Store::open(&config.home)?;
        let prices = prices::Prices::load(&config.home, config.prices.clone());
        Ok(Arc::new(Engine {
            prices,
            config,
            store,
            http: codezal_providers::http_client(),
            reaper,
            env: codezal_exec::scrubbed_env(),
            providers: RwLock::new(Providers::default()),
            sessions: Mutex::new(HashMap::new()),
        }))
    }

    pub fn session(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().ok()?.get(id).cloned()
    }

    pub(crate) fn insert_session(&self, s: Arc<Session>) {
        if let Ok(mut m) = self.sessions.lock() {
            m.insert(s.id.clone(), s);
        }
    }

    pub(crate) fn remove_session(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().ok()?.remove(id)
    }

    pub fn all_sessions(&self) -> Vec<Arc<Session>> {
        self.sessions
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Stores a provider from `providers/set` and makes it the active one.
    pub fn set_provider(&self, cfg: ProviderConfig, model: Option<String>) {
        if let Ok(mut p) = self.providers.write() {
            p.active = Some(cfg.id.clone());
            p.from_client.insert(cfg.id.clone(), cfg);
            if model.is_some() {
                p.model = model;
            }
        }
    }

    pub fn disable_provider(&self, id: &str) -> bool {
        let Ok(mut p) = self.providers.write() else {
            return false;
        };
        let removed = p.from_client.remove(id).is_some();
        if p.active.as_deref() == Some(id) {
            p.active = p.from_client.keys().next_back().cloned();
            p.model = None;
        }
        removed
    }

    /// Providers for `providers/list`, without their headers.
    pub fn list_providers(&self) -> Vec<(String, ApiType, String, bool)> {
        let Ok(p) = self.providers.read() else {
            return vec![];
        };
        let mut out: Vec<_> = p
            .from_client
            .values()
            .map(|c| {
                (
                    c.id.clone(),
                    c.api,
                    c.base_url.clone(),
                    p.active.as_deref() == Some(c.id.as_str()),
                )
            })
            .collect();
        if out.is_empty() {
            if let Some(c) = &self.config.provider {
                out.push((c.id.clone(), c.api, c.base_url.clone(), true));
            }
        }
        out
    }

    /// The provider client and model for a call; `session_model` is the session's own choice, if any. A model
    /// naming its provider goes to that provider; a bare one to the provider in use.
    pub fn resolve(
        &self,
        session_model: Option<&str>,
    ) -> Result<(Arc<dyn Provider>, String), RpcError> {
        let model = session_model
            .map(str::to_string)
            .or_else(|| self.default_model())
            .ok_or_else(|| {
                RpcError::invalid_request(
                    "no model is selected: set CODEZAL_MODEL or the model option",
                )
            })?;
        let model = self.qualify_model(&model);
        let (id, model) = match split_model(&model) {
            Some((p, m)) => (Some(p.to_string()), m.to_string()),
            None => (None, model),
        };
        let Some(id) = id else {
            return Err(RpcError::auth_required(
                "no_provider",
                "no model provider is configured: connect one with /model in codezal, send providers/set, or set \
                 ANTHROPIC_API_KEY, OPENAI_API_KEY or OPENROUTER_API_KEY",
            ));
        };
        let cfg = self.ready(&id).ok_or_else(|| {
            RpcError::auth_required(
                "no_provider",
                format!("provider `{id}` has no key: connect it with /model in codezal, or set its variable"),
            )
        })?;
        Ok((make_provider(cfg, self.http.clone()), model))
    }

    /// The provider a call with the session's model goes to, as [`Engine::resolve`] picks it; for pricing the call.
    pub fn provider_id(&self, session_model: Option<&str>) -> Option<String> {
        let model = session_model
            .map(str::to_string)
            .or_else(|| self.default_model())?;
        split_model(&self.qualify_model(&model)).map(|(p, _)| p.to_string())
    }

    /// The context window of the model a session uses (`session_model`, or the default one): the config's for
    /// that model, else the config's for every model, else the one the lists codezal has give it, else
    /// [`config::DEFAULT_CONTEXT_WINDOW`]. Each model has its own, so that a session moved to a model with a
    /// smaller window compacts before the provider refuses its requests.
    pub fn context_window(&self, session_model: Option<&str>) -> u64 {
        let model = session_model
            .map(str::to_string)
            .or_else(|| self.default_model())
            .map(|m| self.qualify_model(&m));
        let (provider, id) = match model.as_deref().map(|m| (split_model(m), m)) {
            Some((Some((p, m)), _)) => (Some(p), Some(m)),
            Some((None, m)) => (None, Some(m)),
            None => (None, None),
        };
        let own = id.and_then(|m| self.own_window(provider, m));
        own.or(self.config.context_window)
            .or_else(|| id.and_then(|m| self.prices.window(provider, m)))
            .unwrap_or(config::DEFAULT_CONTEXT_WINDOW)
    }

    /// The context window the config gives `model` at `provider`, by its qualified id or its bare one.
    fn own_window(&self, provider: Option<&str>, model: &str) -> Option<u64> {
        provider
            .and_then(|p| self.config.context_windows.get(&qualify(p, model)))
            .or_else(|| self.config.context_windows.get(model))
            .copied()
    }

    /// The context window known for `model` at `provider`, from the config or the lists codezal has; none when
    /// only the default would give one, so a list of models shows no size it does not know.
    pub fn known_window(&self, provider: &str, model: &str) -> Option<u64> {
        self.own_window(Some(provider), model)
            .or_else(|| self.prices.window(Some(provider), model))
    }

    /// The model new sessions use, naming its provider when one is in use.
    pub fn default_model(&self) -> Option<String> {
        // A model a client named with its provider, or picked, goes with the provider in use.
        if let Some(m) = self.providers.read().ok().and_then(|p| p.model.clone()) {
            return Some(match (split_model(&m), self.active_provider()) {
                (None, Some(id)) => qualify(&id, &m),
                _ => m,
            });
        }
        Some(self.qualify_model(self.config.model.as_deref()?))
    }

    /// `value` naming its provider. A bare model goes to the provider in use when that one offers it, else to the
    /// first connected provider whose list has it, else to the provider in use: a model named in the config keeps
    /// its provider after another one was picked.
    pub fn qualify_model(&self, value: &str) -> String {
        if split_model(value).is_some() {
            return value.to_string();
        }
        let active = self.active_provider();
        let lists = |id: &str| self.known_models(id).iter().any(|m| m == value);
        let id = active
            .clone()
            .filter(|a| lists(a))
            .or_else(|| {
                self.provider_entries()
                    .into_iter()
                    .map(|e| e.id)
                    .find(|id| self.connected(id) && lists(id))
            })
            .or(active);
        match id {
            Some(id) => qualify(&id, value),
            None => value.to_string(),
        }
    }

    /// The provider a bare model goes to: the one the client set or picked last, else the config's.
    pub fn active_provider(&self) -> Option<String> {
        let picked = self.providers.read().ok().and_then(|p| p.active.clone());
        picked.or_else(|| self.config.provider.as_ref().map(|c| c.id.clone()))
    }

    /// Provider `id` ready to call, with the key that counts now: one a client set, one typed in this run, the
    /// saved one, then the environment's.
    pub fn ready(&self, id: &str) -> Option<ProviderConfig> {
        let p = self.providers.read().ok()?;
        if let Some(c) = p.from_client.get(id).or_else(|| p.logged_in.get(id)) {
            return Some(c.clone());
        }
        let entry = p.entry(&self.config, id)?;
        if p.logged_out.contains(id) {
            entry.env.clone()
        } else {
            entry.ready().cloned()
        }
    }

    /// Where provider `id`'s key comes from: `client`, `saved`, `env`, `none` (a configured provider that
    /// needs none, or whose variable is unset), or `None` when it cannot be called.
    pub fn key_source(&self, id: &str) -> Option<&'static str> {
        let p = self.providers.read().ok()?;
        if p.from_client.contains_key(id) {
            return Some("client");
        }
        if p.logged_in.contains_key(id) {
            return Some("saved");
        }
        let entry = p.entry(&self.config, id)?;
        if entry.saved.is_some() && !p.logged_out.contains(id) {
            Some("saved")
        } else if entry.env_has_key() {
            Some("env")
        } else if entry.env.is_some() {
            Some("none")
        } else {
            None
        }
    }

    /// Whether provider `id` counts as connected: it has a key, needs none, or is the one in use. One whose
    /// variable is unset is still called when it is in use, as before, but not offered or asked for models.
    pub fn connected(&self, id: &str) -> bool {
        match self.key_source(id) {
            Some("client" | "saved" | "env") => true,
            Some(_) => {
                let entry = self.provider_entry(id);
                entry.is_some_and(|e| e.api_key_env.is_none() && e.api_key_command.is_none())
                    || self.active_provider().as_deref() == Some(id)
            }
            None => false,
        }
    }

    /// Every provider: the config's, then those a client added in this run.
    pub fn provider_entries(&self) -> Vec<ProviderEntry> {
        let mut all = self.config.providers.clone();
        if let Ok(p) = self.providers.read() {
            all.retain(|e| !p.removed.contains(&e.id) && !p.added.iter().any(|a| a.id == e.id));
            all.extend(p.added.iter().cloned());
        }
        all
    }

    /// Provider `id`, of the config or added in this run.
    pub fn provider_entry(&self, id: &str) -> Option<ProviderEntry> {
        let p = self.providers.read().ok()?;
        p.entry(&self.config, id).cloned()
    }

    /// Offers `entry` from now on, as a client added it.
    pub fn add_provider(&self, entry: ProviderEntry) {
        if let Ok(mut p) = self.providers.write() {
            p.added.retain(|e| e.id != entry.id);
            p.logged_out.remove(&entry.id);
            p.logged_in.remove(&entry.id);
            p.added.push(entry);
        }
    }

    /// Stops offering provider `id`, which a client added, and forgets what this run knew of it.
    pub fn remove_provider(&self, id: &str) {
        if let Ok(mut p) = self.providers.write() {
            p.added.retain(|e| e.id != id);
            p.logged_in.remove(id);
            p.logged_out.remove(id);
            p.listed.remove(id);
            p.removed.insert(id.to_string());
        }
    }

    /// Uses `cfg`, with a key typed into a client, for its provider from now on.
    pub fn log_in(&self, cfg: ProviderConfig, models: Option<Vec<ModelInfo>>) {
        if let Ok(mut p) = self.providers.write() {
            p.logged_out.remove(&cfg.id);
            if let Some(m) = models {
                p.listed.insert(cfg.id.clone(), m);
            }
            p.logged_in.insert(cfg.id.clone(), cfg);
        }
    }

    /// Stops using the key saved for `id` in this run.
    pub fn log_out(&self, id: &str) {
        if let Ok(mut p) = self.providers.write() {
            p.logged_in.remove(id);
            p.logged_out.insert(id.to_string());
            p.listed.remove(id);
        }
    }

    pub fn listed(&self, id: &str) -> Option<Vec<ModelInfo>> {
        self.providers.read().ok()?.listed.get(id).cloned()
    }

    pub fn set_listed(&self, id: &str, models: Vec<ModelInfo>) {
        if let Ok(mut p) = self.providers.write() {
            p.listed.insert(id.to_string(), models);
        }
    }

    /// The models the config file lists for provider `id`.
    pub fn configured_models(&self, id: &str) -> Vec<String> {
        let entry = self.provider_entry(id);
        entry.map(|e| e.models).unwrap_or_default()
    }

    /// The models known for provider `id` without asking it: those of the config file, else those it listed.
    pub fn known_models(&self, id: &str) -> Vec<String> {
        let models = self.configured_models(id);
        if !models.is_empty() {
            return models;
        }
        self.listed(id)
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.id)
            .collect()
    }

    /// Whether `value` names a model that can be used: one naming a provider that can be called, or a bare one
    /// the config or the provider in use offers.
    pub fn knows_model(&self, value: &str) -> bool {
        if let Some((p, _)) = split_model(value) {
            return self.ready(p).is_some();
        }
        self.config.model.as_deref() == Some(value)
            || self
                .provider_entries()
                .iter()
                .any(|e| self.known_models(&e.id).iter().any(|m| m == value))
    }

    /// Remembers `value` as the model to start with next time. Sessions open now keep what they use: a session
    /// that never picked a model follows the default, and moving the default under it would switch its model
    /// in the middle of a conversation.
    pub fn remember_model(&self, value: &str) {
        let value = self.qualify_model(value);
        if split_model(&value).is_none() {
            return;
        }
        if let Err(e) = config::save_last_model(self.home(), &value) {
            tracing::warn!("cannot remember the model: {e}");
        }
    }

    /// Remembers `level` as the thinking level sessions opened from now on start with, or forgets it with `None`.
    /// Sessions open now keep theirs.
    pub fn remember_thinking(&self, level: Option<&str>) {
        if let Err(e) = config::save_last_thinking(self.home(), level) {
            tracing::warn!("cannot remember the thinking level: {e}");
        }
    }

    /// Cancels every running turn; used when the client goes away.
    pub fn cancel_all(&self) {
        for s in self.all_sessions() {
            s.cancel();
        }
    }

    pub fn home(&self) -> &Path {
        &self.config.home
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FileConfig, Stored};

    fn engine(home: &Path, json: &str, keys: &[(&str, &str)]) -> Arc<Engine> {
        let env = |k: &str| (k == "GROQ_API_KEY").then(|| "env-key".to_string());
        let file: FileConfig = serde_json::from_str(json).unwrap();
        let stored = Stored {
            keys: keys
                .iter()
                .map(|(k, v)| (k.to_string(), vec![v.to_string()]))
                .collect(),
            last_model: None,
        };
        let config = Config::from_parts_with(home, file, &env, &stored).unwrap();
        Engine::new(config, None).unwrap()
    }

    #[test]
    fn a_model_gets_pdfs_where_its_list_says_it_reads_them() {
        use crate::pictures::Takes;
        let dir = tempfile::tempdir().unwrap();
        let go = r#""provider":{"id":"opencode-go","apiType":"openai","baseUrl":"https://opencode.ai/inference/go/openai/v1"}"#;
        let keys = [("opencode-go", "k")];
        let plain = engine(dir.path(), &format!("{{{go}}}"), &keys);
        let pdfs = |e: &Engine, m: &str| Takes::of(e, Some(m)).pdfs;
        // From the list codezal comes with: OpenCode Go serves models that read PDFs and models that do not.
        assert!(pdfs(&plain, "opencode-go::glm-5.4"));
        assert!(!pdfs(&plain, "opencode-go::kimi-k3.1-pro"));
        // A model no list has: only an API's own endpoint is sent them, and this is not one.
        assert!(!pdfs(&plain, "opencode-go::not-a-model"));
        let on = engine(dir.path(), &format!(r#"{{{go},"pdfInput":true}}"#), &keys);
        assert!(pdfs(&on, "opencode-go::kimi-k3.1-pro"));
        let off = engine(dir.path(), &format!(r#"{{{go},"pdfInput":false}}"#), &keys);
        assert!(!pdfs(&off, "opencode-go::glm-5.4"));
    }

    #[test]
    fn each_model_has_its_own_context_window_unless_the_config_says_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let provider = r#""provider":{"id":"openai","apiType":"openai","baseUrl":"http://o"}"#;
        let plain = engine(dir.path(), &format!("{{{provider}}}"), &[]);
        // From the list codezal comes with.
        assert_eq!(plain.context_window(Some("openai::gpt-4o")), 128_000);
        assert!(plain.context_window(Some("openai::gpt-4.1")) > 1_000_000);
        // A provider no list has takes the window a known one lists the model with.
        assert_eq!(plain.context_window(Some("my-proxy::gpt-4o")), 128_000);
        assert_eq!(
            plain.context_window(Some("openai::not-a-model")),
            config::DEFAULT_CONTEXT_WINDOW
        );
        let set = engine(
            dir.path(),
            &format!(
                r#"{{{provider},"contextWindow":100000,"contextWindows":{{"openai::gpt-4o":64000,"local-model":32000}}}}"#
            ),
            &[],
        );
        assert_eq!(set.context_window(Some("openai::gpt-4o")), 64_000);
        assert_eq!(set.context_window(Some("my-proxy::local-model")), 32_000);
        // The config's one window is for every model it says nothing else about, over the lists.
        assert_eq!(set.context_window(Some("openai::gpt-4.1")), 100_000);
    }

    #[test]
    fn a_list_of_models_shows_only_the_windows_it_knows() {
        let dir = tempfile::tempdir().unwrap();
        let provider = r#""provider":{"id":"openai","apiType":"openai","baseUrl":"http://o"}"#;
        let set = engine(
            dir.path(),
            &format!(
                r#"{{{provider},"contextWindow":100000,"contextWindows":{{"openai::gpt-4o":64000}}}}"#
            ),
            &[],
        );
        assert_eq!(set.known_window("openai", "gpt-4o"), Some(64_000));
        assert!(set.known_window("openai", "gpt-4.1").unwrap() > 1_000_000);
        // The config's one window and the default are guesses for a model nothing lists, not its size.
        assert_eq!(set.known_window("openai", "not-a-model"), None);
    }

    #[test]
    fn a_subagent_works_as_long_as_a_turn_unless_given_fewer_calls() {
        let dir = tempfile::tempdir().unwrap();
        let provider = r#""provider":{"id":"go","apiType":"openai","baseUrl":"http://go"}"#;
        let plain = engine(dir.path(), &format!("{{{provider}}}"), &[]);
        let capped = engine(
            dir.path(),
            &format!(r#"{{{provider},"maxIterations":30,"subagentMaxIterations":50}}"#),
            &[],
        );
        let session = |parent: bool, steps: Option<u32>| {
            let mut s = crate::session::Session::new(
                "s".into(),
                dir.path().into(),
                vec![],
                None,
                String::new(),
            );
            s.parent = parent.then(|| "p".to_string());
            s.agent = steps.map(|n| crate::agents::Agent {
                name: "a".into(),
                description: "d".into(),
                tools: None,
                model: None,
                steps: Some(n),
                prompt: String::new(),
                path: None,
            });
            s
        };
        // No limit of its own: a turn's, and nothing said about it.
        assert_eq!(session(true, None).step_limit(&plain), 200);
        assert!(!session(true, None)
            .system_prompt(&plain, false, false, false)
            .contains("at most"));
        // The config's, then the definition's, never past a turn's.
        assert_eq!(session(true, None).step_limit(&capped), 30);
        assert_eq!(session(true, Some(12)).step_limit(&capped), 12);
        assert!(session(true, Some(12))
            .system_prompt(&capped, false, false, false)
            .contains("at most 12 model calls"));
        // The main session keeps a turn's limit whatever subagents get.
        assert_eq!(session(false, Some(12)).step_limit(&capped), 30);
    }

    #[test]
    fn a_thinking_level_picked_holds_for_the_sessions_after_until_default_is_picked() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(
            dir.path(),
            r#"{"provider":{"id":"go","apiType":"openai","baseUrl":"http://go"}}"#,
            &[],
        );
        assert_eq!(config::last_thinking(dir.path()), None);
        e.remember_model("go::kimi");
        e.remember_thinking(Some("high"));
        assert_eq!(config::last_thinking(dir.path()).as_deref(), Some("high"));
        // The level sits beside the model; saving one keeps the other.
        assert_eq!(
            Stored::load(dir.path()).last_model.as_deref(),
            Some("go::kimi")
        );
        e.remember_thinking(None);
        assert_eq!(config::last_thinking(dir.path()), None);
        assert_eq!(
            Stored::load(dir.path()).last_model.as_deref(),
            Some("go::kimi")
        );
        // A level this build does not know is not handed to a session.
        std::fs::write(dir.path().join("state.json"), r#"{"thinking":"hihg"}"#).unwrap();
        assert_eq!(config::last_thinking(dir.path()), None);
    }

    #[test]
    fn a_model_naming_its_provider_goes_there_and_a_bare_one_to_the_provider_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(
            dir.path(),
            r#"{"model":"kimi","models":["kimi"],"provider":{"id":"go","apiType":"openai","baseUrl":"http://go"}}"#,
            &[("groq", "saved-key")],
        );
        assert_eq!(e.default_model().as_deref(), Some("go::kimi"));
        let (_, m) = e.resolve(None).unwrap();
        assert_eq!(m, "kimi");
        let (_, m) = e.resolve(Some("groq::llama/x:free")).unwrap();
        assert_eq!(m, "llama/x:free");
        assert_eq!(e.key_source("groq"), Some("saved"));
        assert!(e.resolve(Some("deepseek::chat")).is_err());
        assert!(e.knows_model("groq::anything"));
        assert!(!e.knows_model("deepseek::chat"));

        // Picking a model is kept for the next start; sessions open now keep their default.
        e.remember_model("groq::llama");
        assert_eq!(e.default_model().as_deref(), Some("go::kimi"));
        assert_eq!(
            Stored::load(dir.path()).last_model.as_deref(),
            Some("groq::llama")
        );

        // A model the config lists keeps its provider after another was picked.
        assert_eq!(e.qualify_model("kimi"), "go::kimi");
        assert!(e.knows_model("kimi"));
        assert_eq!(e.qualify_model("unlisted"), "go::unlisted");
        assert_eq!(e.qualify_model("groq::x"), "groq::x");

        // Without the saved key the environment's is used.
        e.log_out("groq");
        assert_eq!(e.key_source("groq"), Some("env"));
        assert_eq!(
            e.ready("groq").unwrap().headers["Authorization"],
            "Bearer env-key"
        );
    }
}
