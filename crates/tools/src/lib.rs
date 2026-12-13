//! The tools the model can call.
//!
//! Built-in tools work on the local machine with the engine's own permissions; MCP tools are forwarded to MCP
//! servers ([`mcp`]). Every tool reports its result as text for the model plus optional extras for the client
//! (a diff, file locations, a plan).

pub mod background;
pub mod builtin;
pub mod command;
pub mod fetch;
pub mod mcp;
pub mod removal;
pub mod search;
pub mod sending;
pub mod untrusted;
pub mod web_engine;
pub mod websearch;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codezal_exec::Reaper;
use codezal_protocol::acp::{PlanEntry, ToolCallLocation, ToolKind};
use codezal_providers::{Provider, ToolSpec};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub struct ToolContext {
    pub cwd: PathBuf,
    pub cancel: CancellationToken,
    pub reaper: Option<Arc<Reaper>>,
    /// Environment for commands, with secrets already removed.
    pub env: Vec<(String, String)>,
    /// Whether the model takes images: when it does, reading a picture gives it the picture.
    pub image_input: bool,
    /// Whether the model takes PDFs: when it does, reading one gives it the document.
    pub pdf_input: bool,
    /// The session's background commands.
    pub jobs: Arc<codezal_exec::Jobs>,
    /// The provider and model the session's turn uses, for tools that ask the provider themselves.
    pub model: Option<SessionModel>,
    /// The sandbox commands run in, in the `sandbox` mode.
    pub sandbox: Option<Arc<codezal_exec::Sandbox>>,
    /// Where `web_search` searches ([`websearch::route`]).
    pub search: websearch::Route,
}

/// A provider client with the model to ask it for.
#[derive(Clone)]
pub struct SessionModel {
    pub provider: Arc<dyn Provider>,
    pub model: String,
    /// The session's id, which some gateways need on every request of a conversation.
    pub session: Option<String>,
}

impl ToolContext {
    /// Resolves a path argument against the session's working directory.
    pub fn resolve(&self, p: &str) -> PathBuf {
        resolve_path(&self.cwd, p)
    }
}

/// A path argument from `cwd`. The places a call reaches are worked out with this too, so the path asked about
/// is the path used. A drive written as bash on Windows writes it (`/c/x`) is read as that drive.
pub fn resolve_path(cwd: &Path, p: &str) -> PathBuf {
    cwd.join(codezal_exec::native_path(p))
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileDiff {
    pub path: String,
    pub old_text: Option<String>,
    pub new_text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolOutput {
    /// What the model sees.
    pub text: String,
    pub is_error: bool,
    pub diff: Option<FileDiff>,
    pub locations: Vec<ToolCallLocation>,
    /// Set by the plan tool: the new plan to show the client.
    pub plan: Option<Vec<PlanEntry>>,
    /// Pictures and documents for the model (`Part::Image`, `Part::Document`), sent with `text`.
    pub images: Vec<codezal_providers::Part>,
}

impl ToolOutput {
    pub fn ok(text: impl Into<String>) -> Self {
        ToolOutput {
            text: text.into(),
            ..Default::default()
        }
    }
    pub fn error(text: impl Into<String>) -> Self {
        ToolOutput {
            text: text.into(),
            is_error: true,
            ..Default::default()
        }
    }
}

/// The reach of an "always allow" answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Approval {
    /// Every later call of the tool in the session.
    Tool,
    /// A shell command's simple commands, as [`command::split`] gives them: "always" remembers a
    /// [`command::Rule`] for each.
    Commands(Vec<Vec<String>>),
    /// Later calls on the same site, as [`fetch::site`] names it.
    Site(String),
    /// Nothing: the call is asked about every time.
    Once,
}

#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn kind(&self) -> ToolKind;
    /// Whether calls of it given next to each other may run at the same time: a tool that only reads, searches
    /// or fetches finds the same whichever call runs first. A tool that changes something, or whose effects are
    /// not known (an MCP server's), runs alone.
    fn parallel(&self) -> bool {
        matches!(
            self.kind(),
            ToolKind::Read | ToolKind::Search | ToolKind::Fetch
        )
    }
    /// Whether the asking permission mode asks before running it.
    fn needs_permission(&self) -> bool;
    /// One line describing this call for the client.
    fn title(&self, args: &Value) -> String;
    fn locations(&self, _args: &Value, _ctx_cwd: &Path) -> Vec<ToolCallLocation> {
        Vec::new()
    }
    /// What answering "always allow" to this call would cover.
    fn approval(&self, _args: &Value) -> Approval {
        Approval::Tool
    }
    /// The recursive or forced deletions this call makes, which are asked about in every mode when they may reach
    /// outside the working folder.
    fn removals(&self, _args: &Value) -> removal::Removals {
        removal::Removals::default()
    }
    /// Every word of the shell commands this call runs, read leniently ([`removal::words`]), for the check that
    /// asks before a call reaches the saved API keys whether or not the command can be told apart for a rule.
    fn command_words(&self, _args: &Value) -> Vec<Vec<String>> {
        Vec::new()
    }
    /// Whether this call may send data off the machine ([`sending::sends_out`]), which is asked about in every
    /// mode, each time.
    fn sends_out(&self, _args: &Value) -> bool {
        false
    }
    /// The change this call would make to a file, worked out without making it, so the user asked to allow it
    /// sees what they allow. `None` when the call changes no file or the change cannot be known before it runs.
    async fn preview(&self, _args: &Value, _cwd: &Path) -> Option<FileDiff> {
        None
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput;
}

#[derive(Clone, Default)]
pub struct Registry {
    /// Each tool with its name, kept so that finding a tool does not build every tool's spec: some specs are
    /// built from files on disk.
    tools: Vec<(String, Arc<dyn Tool>)>,
}

impl Registry {
    pub fn builtin() -> Registry {
        let mut r = Registry::default();
        for t in builtin::all() {
            r.add(t);
        }
        r
    }

    pub fn add(&mut self, tool: Arc<dyn Tool>) {
        let name = tool.spec().name;
        self.tools.retain(|(n, _)| *n != name);
        self.tools.push((name, tool));
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| t.clone())
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools.iter().map(|(_, t)| t.spec()).collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.tools.iter().map(|(n, _)| n.clone()).collect()
    }
}

/// Parses a tool's argument text. Models occasionally send an empty string for "no arguments".
pub fn parse_args(arguments: &str) -> Result<Value, String> {
    if arguments.trim().is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    match serde_json::from_str::<Value>(arguments) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(_) => Err("the tool arguments must be a JSON object".into()),
        Err(e) => Err(format!("the tool arguments are not valid JSON: {e}")),
    }
}
