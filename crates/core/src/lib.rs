//! Codezal's agent.
//!
//! [`Engine`] holds what all sessions share (settings, the session store, provider configuration, the process
//! reaper). [`session::Session`] runs turns. [`server`] speaks ACP over a pair of byte streams and is the only
//! way clients reach the engine, the TUI included.

pub mod agents;
pub mod compact;
pub mod config;
pub mod convert;
pub mod folders;
pub mod project_mcp;
pub mod prompt;
pub mod server;
pub mod session;
pub mod subagent;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use codezal_exec::Reaper;
use codezal_protocol::RpcError;
use codezal_providers::{make_provider, ApiType, Provider, ProviderConfig};
use codezal_store::Store;

pub use config::Config;
pub use session::Session;

/// What the engine needs from the client: notifications and permission questions.
#[async_trait::async_trait]
pub trait Client: Send + Sync {
    fn notify(&self, n: codezal_protocol::SessionNotification);
    async fn request_permission(
        &self,
        req: codezal_protocol::RequestPermissionRequest,
    ) -> Result<codezal_protocol::RequestPermissionResponse, RpcError>;
}

#[derive(Default)]
struct Providers {
    /// Set by the client with `providers/set`, by id.
    from_client: BTreeMap<String, ProviderConfig>,
    /// Id of the client provider in use: the one set last.
    active: Option<String>,
    /// Model named with the active client provider (`_meta.model`).
    model: Option<String>,
}

pub struct Engine {
    pub config: Config,
    pub store: Store,
    pub http: reqwest::Client,
    pub reaper: Option<Arc<Reaper>>,
    /// Environment handed to commands, with secrets removed.
    pub env: Vec<(String, String)>,
    providers: RwLock<Providers>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

impl Engine {
    pub fn new(config: Config, reaper: Option<Arc<Reaper>>) -> anyhow::Result<Arc<Engine>> {
        let store = Store::open(&config.home)?;
        Ok(Arc::new(Engine {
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

    /// The provider client and model for a call; `session_model` is the session's own choice, if any.
    pub fn resolve(
        &self,
        session_model: Option<&str>,
    ) -> Result<(Arc<dyn Provider>, String), RpcError> {
        let (cfg, client_model) = {
            let p = self
                .providers
                .read()
                .map_err(|_| RpcError::internal("provider lock poisoned"))?;
            match p.active.as_ref().and_then(|id| p.from_client.get(id)) {
                Some(c) => (Some(c.clone()), p.model.clone()),
                None => (self.config.provider.clone(), None),
            }
        };
        let Some(cfg) = cfg else {
            return Err(RpcError::auth_required(
                "no_provider",
                "no model provider is configured: send providers/set, or set ANTHROPIC_API_KEY, OPENAI_API_KEY or \
                 OPENROUTER_API_KEY",
            ));
        };
        let model = session_model
            .map(str::to_string)
            .or(client_model)
            .or_else(|| self.config.model.clone())
            .ok_or_else(|| {
                RpcError::invalid_request(
                    "no model is selected: set CODEZAL_MODEL or the model option",
                )
            })?;
        Ok((make_provider(cfg, self.http.clone()), model))
    }

    pub fn default_model(&self) -> Option<String> {
        let from_client = self.providers.read().ok().and_then(|p| p.model.clone());
        from_client.or_else(|| self.config.model.clone())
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
