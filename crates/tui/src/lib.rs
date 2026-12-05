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

use std::path::{Path, PathBuf};

use anyhow::Result;

pub struct Options {
    /// The codezal executable, started as `<exe> acp`.
    pub exe: PathBuf,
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
    /// Finds a newer release than this one, to tell of under the banner; it runs beside the TUI, which does not
    /// wait for it.
    pub newer: Option<std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send>>>,
}

pub async fn run(opts: Options) -> Result<()> {
    app::run(opts).await
}

pub fn default_log(home: &Path) -> PathBuf {
    home.join("logs").join("agent.log")
}
