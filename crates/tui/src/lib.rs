//! Codezal's terminal UI. It starts `codezal acp` as a child process and talks to it over ACP only.
//!
//! Enter sends a message; while a turn runs, Enter adds the message to that turn (steering) and Esc stops it.
//! Slash commands manage sessions: /new, /sessions, /resume, /mode, /model, /help, /quit.

mod app;
mod clipboard;
mod diff;
mod editor;
mod export;
mod gitdiff;
mod groups;
mod highlight;
mod history;
mod images;
mod jobs;
mod keys;
mod markdown;
mod mention;
mod notify;
mod paste;
mod picker;
mod prefs;
mod question;
mod slash;
mod stream;
mod term;
mod theme;
mod view;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use anyhow::Result;

pub struct Options {
    /// The agent to start: `codezal acp`, or another ACP agent the config file names.
    pub agent: codezal_client::Launch,
    /// Codezal's own agent, to go back to from another.
    pub own: codezal_client::Launch,
    /// The config file's `agents`, which `/providers` offers to switch to with the subscriptions.
    pub agents: serde_json::Value,
    /// Whether `agent` is the one picked last rather than one the command line asked for: when it does not start,
    /// Codezal's own starts in its place and the reason is said.
    pub remembered: bool,
    /// Remembers the agent picked in `/providers` for the next start, by its name; `None` for Codezal's own.
    pub remember: Remember,
    pub cwd: PathBuf,
    /// Where the agent's stderr goes.
    pub log: PathBuf,
    pub model: Option<String>,
    /// Session to open instead of starting a new one.
    pub resume: Option<String>,
    /// Codezal's folder, where the messages typed before are kept for ↑.
    pub home: PathBuf,
    /// The `tui` object of the config file, read here: its colours (`theme`), keys (`keys`) and when to notify
    /// (`notifications`). Mistakes in it are said in the transcript and leave the defaults in their place.
    pub tui: serde_json::Value,
    /// Looks for a newer release than this one, installing it unless the config says not to, to tell of under the
    /// banner. It is run at the start and every hour after, beside the TUI, which does not wait for it.
    pub newer: Option<Arc<dyn Fn() -> NewerFuture + Send + Sync>>,
    /// Looks for a newer release now and installs it, for `/update`; an error says why it could not look.
    pub update_now: Arc<dyn Fn() -> UpdateFuture + Send + Sync>,
}

/// Keeps the agent picked in `/providers` for the next start: its name, or `None` for Codezal's own.
pub type Remember = Arc<dyn Fn(Option<&str>) -> std::io::Result<()> + Send + Sync>;

/// One look for a newer release; `None` when there is none, or no answer to tell of.
pub type NewerFuture = Pin<Box<dyn Future<Output = Option<Update>> + Send>>;

/// `/update`'s look for a newer release and its install.
pub type UpdateFuture = Pin<Box<dyn Future<Output = Result<Update, String>> + Send>>;

/// What looking for a newer release came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    /// This is the latest.
    Latest,
    /// A newer one is out and was not installed; `how` says how to get it.
    Out { version: String, how: String },
    /// A newer one was installed; the next start runs it.
    Installed(String),
    /// Installing a newer one failed, for `why`.
    Failed { version: String, why: String },
}

pub async fn run(opts: Options) -> Result<()> {
    app::run(opts).await
}

pub fn default_log(home: &Path) -> PathBuf {
    home.join("logs").join("agent.log")
}

/// Where `agent`'s stderr goes: Codezal's agent writes [`default_log`], another agent a log of its own name, so the
/// two do not overwrite each other.
pub fn agent_log(home: &Path, agent: &codezal_client::Launch) -> PathBuf {
    match &agent.name {
        None => default_log(home),
        Some(name) => home.join("logs").join(format!("agent-{name}.log")),
    }
}
