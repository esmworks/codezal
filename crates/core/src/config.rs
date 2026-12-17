//! Settings: `<home>/config.json` plus environment variables.
//!
//! A client may configure providers over ACP (`providers/set`); that always wins. Without one, a provider is
//! taken from the config file or from a well-known API key variable, so `codezal` also works on its own. Keys come
//! from the environment, or from `<home>/auth.json` once someone typed one into a client ([`crate::auth`]); the
//! config file only names the variable. The model last picked in a client is remembered in `<home>/state.json`
//! and used at the next start, unless `CODEZAL_MODEL` says otherwise.
//!
//! MCP servers listed under `mcpServers` join every session, next to those an ACP client names. A repository's
//! own servers come only through [`crate::project_mcp`], after the person allowed them: a server is a program
//! codezal starts, and a repository should not be able to make codezal run one by being opened.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use codezal_protocol::{EnvVariable, HttpHeader, McpServer};
use codezal_providers::{ApiType, ProviderConfig};
use serde::Deserialize;
use serde_json::Value;

mod key_command;
pub(crate) mod picked;
mod sandbox;
mod search_engine;
pub use picked::InFile;
pub use sandbox::SandboxSettings;

#[derive(Debug, Clone)]
pub struct Config {
    pub home: PathBuf,
    /// Model used when neither the session nor the client picked one.
    pub model: Option<String>,
    /// Provider used when the client configured none.
    pub provider: Option<ProviderConfig>,
    /// Every provider a client can offer: those of the config file, then the known ones not named there.
    pub providers: Vec<ProviderEntry>,
    /// Models offered in the session's model selector.
    pub models: Vec<String>,
    /// The context window of every model, when the config file sets one; the model's own is found with
    /// [`crate::Engine::context_window`].
    pub context_window: Option<u64>,
    /// Context windows by `provider::model` or a bare model id, where the lists codezal has are wrong or say
    /// nothing; they beat `context_window`.
    pub context_windows: BTreeMap<String, u64>,
    pub max_output_tokens: u32,
    /// Model calls allowed in one turn before it stops with `max_turn_requests`.
    pub max_iterations: u32,
    /// Model calls a subagent gets for its task when one is set, the last of them spent on its answer. None by
    /// default: a subagent works as long as a turn may, since one stopped midway leaves its task undone.
    pub subagent_max_iterations: Option<u32>,
    /// `full-access`, `auto`, `ask` or `plan`.
    pub default_mode: String,
    /// Whether the model takes images. Off for models that reject them: an image in the history would make
    /// every later request fail.
    pub image_input: bool,
    /// Whether models read PDFs whole, pages and all. Unset, each model that the model lists (models.dev's) say
    /// reads PDFs does, and a model no list has only on Anthropic's and OpenAI's own endpoints; `true` every
    /// model, which a model that cannot refuses; `false` none. A model that does not gets a note that the PDF is
    /// not shown.
    pub pdf_input: Option<bool>,
    /// Where the model gets `web_search`, which has the provider search the web itself. Unset, only on
    /// Anthropic's and OpenAI's own endpoints, which have that search; `true` also on other services speaking
    /// those APIs, which may not; `false` nowhere.
    pub web_search: Option<bool>,
    /// The search engine `web_search` uses with every provider in place of the provider's own search, when the
    /// config names one (`searchEngine`); `webSearch: false` still turns searching off.
    pub search_engine: Option<std::sync::Arc<codezal_tools::web_engine::Engine>>,
    /// The model the `advisor` tool asks (`advisorModel`, `provider::model` or a model of the provider in use);
    /// unset, the model gets no advisor. Only the person's own config names it: the whole conversation goes there.
    pub advisor_model: Option<String>,
    /// Whether the session's model titles a new session after its first answer (`autoTitle`, on unless `false`);
    /// off, the title is the first message's first line. `CODEZAL_AUTO_TITLE=0` turns it off too, for tests whose
    /// scripted provider counts the calls a turn makes.
    pub auto_title: bool,
    /// Which of the settings a client may pick this file names; those stay as it says ([`InFile`]).
    pub in_file: InFile,
    /// Whether MCP servers' tools are held back behind `tool_search` and `call_tool`. Unset, they are once they
    /// would take more than about 20k tokens, or a tenth of a smaller window; `true` always; `false` never.
    pub tool_search: Option<bool>,
    /// Minutes after a turn that the provider's cache of its last request is kept alive, when the turn does not
    /// say ([`crate::session::keep_warm`]); 0 keeps it for none.
    pub keep_cache_warm: u64,
    /// How often the cache is kept alive: a little under its five minutes. `CODEZAL_KEEP_WARM_EVERY` (seconds)
    /// changes it, for tests that cannot wait.
    pub keep_warm_every: std::time::Duration,
    /// How hard models think (`low`, `medium`, `high`, `xhigh`, `max`); `None` leaves it to each model's
    /// default.
    pub thinking: Option<String>,
    pub compaction: Compaction,
    /// What commands may do in the `sandbox` mode.
    pub sandbox: SandboxSettings,
    /// MCP servers from the config file, with `${VAR}` references already filled in.
    pub mcp_servers: Vec<ConfiguredMcp>,
    /// Why servers of the config file were left out, for the client to show.
    pub mcp_problems: Vec<String>,
    /// Prices that beat the lists', by `provider::model` or a bare model id.
    pub prices: BTreeMap<String, crate::prices::Price>,
    /// Other settings of the config file that were left out and why, for the client to show.
    pub config_problems: Vec<String>,
    /// Tools, commands, sites and folders allowed or refused everywhere ([`crate::permissions`]).
    pub permissions: crate::permissions::Rules,
    /// Settings for the sessions of a folder and the folders in it ([`project_settings`]).
    pub projects: Vec<(PathBuf, ProjectSettings)>,
    /// Whether the terminal UI looks, at each start and hourly, for a newer release ([`crate::update`]).
    pub check_for_updates: bool,
    /// Whether a newer release it finds is installed then, rather than only told of.
    pub auto_update: bool,
    /// Whether the agent keeps a memory across sessions and gets it in its system prompt ([`crate::memory`]).
    pub memory: bool,
    /// Commands run at points of every session's turns ([`crate::hooks`]).
    pub hooks: crate::hooks::Hooks,
    /// The terminal UI's own settings (its colours and keys), an object or `Null`. Kept as written: the UI reads
    /// it and says what it cannot use, so the agent need not know its settings.
    pub tui: Value,
    /// Other ACP agents a front end can start in place of Codezal's own (`codezal --agent <name>`), an object or
    /// `Null`, read by the front ends. Only the user's own file names them: a repository's settings cannot, since
    /// an entry is a program to run.
    pub agents: Value,
}

/// When the history is summarised to free context, and how much of it is kept as it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Compaction {
    /// Whether it happens on its own as the context fills; off, it still happens when the provider refuses a
    /// request as too long, and when the user asks.
    pub auto: bool,
    /// Context left free: compaction starts once the context passes the window minus this. Unset, it follows
    /// the window of the model in use ([`Compaction::default_reserve`]).
    pub reserve_tokens: Option<u64>,
    /// The most context compaction lets build up, whatever the window: each call pays for the whole context, so a
    /// client may want it smaller than a large window allows.
    pub limit_tokens: Option<u64>,
    /// About how much of the newest history stays as it is.
    pub keep_recent_tokens: u64,
    /// The longest answer asked for, which the default reserve leaves room for.
    pub max_output_tokens: u32,
}

/// The context window of a model nothing says anything about.
pub const DEFAULT_CONTEXT_WINDOW: u64 = 200_000;

impl Compaction {
    /// The default headroom: room for a full answer and the tool output that may follow it, and at least 15% of
    /// the window, since the context is measured only at each answer and estimated in between.
    pub fn default_reserve(context_window: u64, max_output_tokens: u32) -> u64 {
        (context_window * 15 / 100).max(u64::from(max_output_tokens) + 4096)
    }

    /// The context size from which compaction starts. The reserve never takes more than half the window, so a
    /// large one on a small window still leaves a conversation room to grow.
    pub fn threshold(&self, context_window: u64) -> u64 {
        let reserve = self
            .reserve_tokens
            .unwrap_or_else(|| Self::default_reserve(context_window, self.max_output_tokens));
        let by_window = context_window - reserve.min(context_window / 2);
        self.limit_tokens.map_or(by_window, |l| by_window.min(l))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileCompaction {
    auto: Option<bool>,
    reserve_tokens: Option<u64>,
    limit_tokens: Option<u64>,
    keep_recent_tokens: Option<u64>,
}

/// A provider a client can offer, with the keys found for it.
#[derive(Debug, Clone)]
pub struct ProviderEntry {
    pub id: String,
    pub name: String,
    pub api: ApiType,
    pub base_url: String,
    /// The variable its key is read from.
    pub api_key_env: Option<String>,
    /// The command its key is read from, over the variable.
    pub api_key_command: Option<String>,
    /// Models the config file lists for it; empty when the provider is to be asked.
    pub models: Vec<String>,
    /// Named in the config file rather than only known to codezal.
    pub configured: bool,
    /// Added from a client and kept in `providers.json` rather than written in `config.json`: a client may remove
    /// it again.
    pub added: bool,
    /// Ready to call with the key saved in auth.json.
    pub saved: Option<ProviderConfig>,
    /// Ready to call with the key from the environment, or, for one of the config file, with none: a local
    /// server may need no key.
    pub env: Option<ProviderConfig>,
}

impl ProviderEntry {
    /// The provider ready to call; a saved key wins over the environment's, since typing it was the later act.
    pub fn ready(&self) -> Option<&ProviderConfig> {
        self.saved.as_ref().or(self.env.as_ref())
    }

    /// The same provider with `key`.
    pub fn with_key(&self, key: &str) -> ProviderConfig {
        ProviderConfig::with_key(&self.id, self.api, &self.base_url, key)
    }

    /// The same provider with `keys`, the first used until it reaches its limit.
    pub fn with_keys(&self, keys: &[String]) -> ProviderConfig {
        ProviderConfig::with_keys(&self.id, self.api, &self.base_url, keys)
    }

    /// Whether its environment variable holds a key.
    pub fn env_has_key(&self) -> bool {
        self.env.as_ref().is_some_and(|c| !c.headers.is_empty())
    }
}

/// What earlier runs left in the home folder: saved keys and the model last picked. Not `Debug`: it holds keys.
#[derive(Default)]
pub struct Stored {
    /// Each provider's saved keys, its first key first.
    pub keys: BTreeMap<String, Vec<String>>,
    /// `provider::model`, as [`crate::qualify`] writes it.
    pub last_model: Option<String>,
}

impl Stored {
    pub fn load(home: &Path) -> Stored {
        Stored {
            keys: crate::auth::load_keys(home),
            last_model: saved_text(home, "model"),
        }
    }
}

/// The thinking level picked last, in this run or an earlier one. Read anew for each session it is asked for, so
/// a level picked in one session holds for the next without a restart.
pub fn last_thinking(home: &Path) -> Option<String> {
    saved_text(home, "thinking").filter(|l| THINKING_LEVELS.contains(&l.as_str()))
}

fn saved_text(home: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(home.join("state.json")).ok()?;
    serde_json::from_str::<Value>(&text)
        .ok()?
        .get(key)?
        .as_str()
        .map(str::to_string)
}

/// Remembers the model picked last, for the next start.
pub fn save_last_model(home: &Path, model: &str) -> std::io::Result<()> {
    save_state(home, "model", Some(model))
}

/// Remembers the thinking level picked last, for the sessions opened after; `None` forgets it, so the config's
/// or the model's own applies again.
pub fn save_last_thinking(home: &Path, level: Option<&str>) -> std::io::Result<()> {
    save_state(home, "thinking", level)
}

/// The agent picked last in `/providers`, by its name in `agents` or a subscription's; `None` for Codezal's own.
pub fn last_agent(home: &Path) -> Option<String> {
    saved_text(home, "agent").filter(|n| !n.is_empty())
}

/// Remembers the agent picked last, for the next start; `None` goes back to Codezal's own.
pub fn save_last_agent(home: &Path, name: Option<&str>) -> std::io::Result<()> {
    save_state(home, "agent", name)
}

/// Sets `key` in `state.json` to `value`, or takes it out, keeping the rest of the file.
fn save_state(home: &Path, key: &str, value: Option<&str>) -> std::io::Result<()> {
    update_state(home, |state| match value {
        Some(v) => {
            state.insert(key.to_string(), Value::String(v.into()));
        }
        None => {
            state.remove(key);
        }
    })
}

/// Changes `state.json` with `change`, keeping the rest of the file. One change at a time: requests are answered
/// side by side and each reads the whole file first, so two at once, a model picked while a setting is, would
/// otherwise each put back the file without the other's change.
pub(crate) fn update_state(
    home: &Path,
    change: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> std::io::Result<()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(home)?;
    let path = home.join("state.json");
    let mut state = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default();
    change(&mut state);
    let state = Value::Object(state);
    let tmp = home.join(format!(".state.json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, format!("{state:#}\n"))?;
    std::fs::rename(&tmp, path)
}

/// The `thinking` levels: the effort levels Anthropic models take; OpenAI's APIs get the nearest they know.
pub const THINKING_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// A setting kept as written for the front ends to read, when it is an object; anything else is left out and said.
fn front_end_object(key: &str, v: Option<Value>, problems: &mut Vec<String>) -> Value {
    match v {
        None | Some(Value::Null) => Value::Null,
        Some(v @ Value::Object(_)) => v,
        Some(other) => {
            problems.push(format!(
                "`{key}` in the config file was left out: it is {other}, not an object"
            ));
            Value::Null
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileConfig {
    model: Option<String>,
    #[serde(default)]
    models: Vec<String>,
    provider: Option<FileProvider>,
    /// More providers, by id; `provider` stays the default.
    #[serde(default)]
    providers: InOrder<FileProvider>,
    context_window: Option<u64>,
    /// Context windows by `provider::model` or bare model id.
    #[serde(default)]
    context_windows: BTreeMap<String, u64>,
    max_output_tokens: Option<u32>,
    max_iterations: Option<u32>,
    subagent_max_iterations: Option<u32>,
    default_mode: Option<String>,
    image_input: Option<bool>,
    pdf_input: Option<bool>,
    web_search: Option<bool>,
    advisor_model: Option<String>,
    auto_title: Option<bool>,
    tool_search: Option<bool>,
    keep_cache_warm: Option<u64>,
    thinking: Option<String>,
    check_for_updates: Option<bool>,
    auto_update: Option<bool>,
    memory: Option<bool>,
    /// Read on its own, so that a mistake in it leaves out only these settings rather than stopping codezal.
    compaction: Option<Value>,
    /// Read on its own, as `compaction` is.
    sandbox: Option<Value>,
    /// Read on its own, as `compaction` is.
    search_engine: Option<Value>,
    /// Read entry by entry, so that one malformed server leaves out only itself.
    #[serde(default)]
    mcp_servers: BTreeMap<String, Value>,
    /// What models cost, per million tokens, where the lists codezal has are wrong or say nothing.
    #[serde(default)]
    prices: BTreeMap<String, crate::prices::Price>,
    /// Read on its own, so that a mistake in it leaves out only these rules.
    permissions: Option<Value>,
    /// Settings by folder, each read on its own.
    #[serde(default)]
    projects: BTreeMap<String, Value>,
    /// Read on its own, so that a mistake in it leaves out only the hooks.
    hooks: Option<Value>,
    /// The terminal UI's settings, read by the UI.
    tui: Option<Value>,
    /// Other ACP agents, read by the front ends.
    agents: Option<Value>,
    /// What was left out while the file was put together with others, such as `mcp.json`.
    #[serde(skip)]
    problems: Vec<String>,
}

/// One entry of `mcpServers`: a program to start (`command`, `args`, `env`) or an HTTP endpoint (`url`,
/// `headers`). Unknown fields are refused so that a misspelt `env` or `headers` does not silently drop a key.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileMcpServer {
    #[serde(rename = "type")]
    kind: Option<String>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    /// Folder to start a `command` in, relative to the session's.
    cwd: Option<String>,
    #[serde(default = "yes")]
    enabled: bool,
    /// The opposite of `enabled`, as other MCP clients write it.
    #[serde(default)]
    disabled: bool,
    /// The server's tools the model gets, by name (`*` for any text); all when left out.
    enabled_tools: Option<Vec<String>>,
    /// Tools the model does not get, by name (`*` for any text).
    #[serde(default)]
    disabled_tools: Vec<String>,
    /// Seconds the server may take to start and list its tools.
    startup_timeout: Option<u64>,
    /// Seconds one call of its tools may take.
    tool_timeout: Option<u64>,
}

/// An MCP server as a settings file names it, with what codezal does with it beyond starting it.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfiguredMcp {
    pub server: McpServer,
    pub options: McpOptions,
}

impl ConfiguredMcp {
    pub fn name(&self) -> &str {
        self.server.name()
    }
}

/// Which of a server's tools the model gets, and how long the server and its tools may take.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpOptions {
    pub enabled_tools: Option<Vec<String>>,
    pub disabled_tools: Vec<String>,
    pub startup_timeout: Option<std::time::Duration>,
    pub tool_timeout: Option<std::time::Duration>,
}

impl McpOptions {
    /// Whether the model gets the server's tool `name`.
    pub fn allows(&self, name: &str) -> bool {
        let named = |list: &[String]| list.iter().any(|p| crate::hooks::glob(p, name));
        self.enabled_tools.as_deref().is_none_or(named) && !named(&self.disabled_tools)
    }

    /// The names in `enabledTools` and `disabledTools` that match none of `tools`: most likely a typo, which
    /// would otherwise go unnoticed.
    pub fn unmatched(&self, tools: &[&str]) -> Vec<String> {
        self.enabled_tools
            .iter()
            .flatten()
            .chain(&self.disabled_tools)
            .filter(|p| !tools.iter().any(|t| crate::hooks::glob(p, t)))
            .cloned()
            .collect()
    }
}

/// A JSON object read in the order it was written; the first provider is the default when `provider` is missing,
/// and a map sorted by name would pick another.
#[derive(Debug)]
struct InOrder<T>(Vec<(String, T)>);

impl<T> Default for InOrder<T> {
    fn default() -> Self {
        InOrder(Vec::new())
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for InOrder<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visit<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visit<T> {
            type Value = InOrder<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, T>()? {
                    out.push((k, v));
                }
                Ok(InOrder(out))
            }
        }
        d.deserialize_map(Visit(std::marker::PhantomData))
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileProvider {
    #[serde(default)]
    id: Option<String>,
    /// Shown in clients; the id when missing.
    name: Option<String>,
    api_type: String,
    base_url: String,
    /// Name of the environment variable holding the key; the key itself never goes in this file.
    api_key_env: Option<String>,
    /// A command that prints the key (a password manager's, the system keychain's); used over the variable.
    api_key_command: Option<String>,
    /// Models to offer for it. Under `providers` only; the top-level `models` belong to `provider`.
    #[serde(default)]
    models: Vec<String>,
    /// Read from `providers.json`, where a client keeps the providers it added.
    #[serde(skip)]
    added: bool,
}

/// Where a project keeps its own settings, under its repository (or its folder outside one).
pub const PROJECT_FILE: &str = ".codezal/config.json";

/// Settings for the sessions of one project, from the project's own `.codezal/config.json` and from the
/// `projects` of the config file. A repository is opened, not trusted: its file may refuse tools, pick a model or a
/// thinking level and ask more, but never allow tools or ask less. The config file's entry, being the user's own,
/// may set all of it, and wins.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectSettings {
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub default_mode: Option<String>,
    pub permissions: crate::permissions::Rules,
    /// Only from the user's own `projects` entries.
    pub hooks: crate::hooks::Hooks,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileProjectSettings {
    model: Option<String>,
    thinking: Option<String>,
    default_mode: Option<String>,
    permissions: Option<Value>,
    hooks: Option<Value>,
    /// Anything else, which is named as left out rather than failing the whole file.
    #[serde(flatten)]
    rest: BTreeMap<String, Value>,
}

impl FileProjectSettings {
    /// The settings `from` gives, `trusted` when they are the user's own; what is left out is said in `problems`.
    fn read(self, from: &str, trusted: bool, problems: &mut Vec<String>) -> ProjectSettings {
        let mut out = ProjectSettings {
            model: self.model.filter(|m| !m.trim().is_empty()),
            ..Default::default()
        };
        match self.thinking {
            Some(level) if THINKING_LEVELS.contains(&level.as_str()) => out.thinking = Some(level),
            Some(other) => problems.push(format!(
                "{from}: unknown thinking level `{other}` was left out; use {}",
                THINKING_LEVELS.join(", ")
            )),
            None => {}
        }
        match self.default_mode.as_deref() {
            None => {}
            Some(mode @ (MODE_FULL_ACCESS | MODE_AUTO | MODE_SANDBOX)) if !trusted => problems.push(format!(
                "{from}: `defaultMode` `{mode}` was left out; a project may ask more, not less"
            )),
            Some(MODE_SANDBOX) if !codezal_exec::Sandbox::available() => problems.push(format!(
                "{from}: `defaultMode` `{MODE_SANDBOX}` was left out; this system has no sandbox for commands"
            )),
            Some(mode @ (MODE_ASK | MODE_PLAN | MODE_AUTO | MODE_FULL_ACCESS | MODE_SANDBOX)) => {
                out.default_mode = Some(mode.to_string())
            }
            Some(other) => problems.push(format!(
                "{from}: unknown defaultMode `{other}` was left out; use {MODE_ASK}, {MODE_AUTO}, {MODE_FULL_ACCESS}, {MODE_PLAN} or {MODE_SANDBOX}"
            )),
        }
        if let Some(v) = self.permissions {
            match serde_json::from_value::<crate::permissions::Lists>(v) {
                Ok(mut lists) => {
                    if !trusted && !lists.allow.is_empty() {
                        problems.push(format!(
                            "{from}: `permissions.allow` was left out; a project may refuse tools, not allow them"
                        ));
                        lists.allow.clear();
                    }
                    out.permissions = crate::permissions::Rules::read(&lists, from, problems);
                }
                Err(e) => problems.push(format!("{from}: `permissions` was left out ({e})")),
            }
        }
        match self.hooks {
            None => {}
            Some(_) if !trusted => problems.push(format!(
                "{from}: `hooks` was left out; hooks run programs, so only your own config file can set them"
            )),
            Some(v) => {
                out.hooks = crate::hooks::Hooks::read(v, &format!("{from}: `hooks`"), problems)
            }
        }
        for key in self.rest.keys() {
            problems.push(format!(
                "{from}: `{key}` was left out; it is not a project setting"
            ));
        }
        out
    }
}

impl ProjectSettings {
    /// `over`'s settings in place of these where it has them; the rules of both hold.
    fn and(mut self, over: ProjectSettings) -> ProjectSettings {
        self.model = over.model.or(self.model);
        self.thinking = over.thinking.or(self.thinking);
        self.default_mode = over.default_mode.or(self.default_mode);
        self.permissions.extend(over.permissions);
        self.hooks.extend(over.hooks);
        self
    }
}

/// The settings for sessions in `cwd`: its repository's `.codezal/config.json`, then the `projects` entry of the
/// config file whose folder holds `cwd` most closely. What was left out is said in the second value.
pub fn project_settings(config: &Config, cwd: &Path) -> (ProjectSettings, Vec<String>) {
    let mut problems = Vec::new();
    let root = crate::prompt::git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let path = root.join(PROJECT_FILE);
    let shown = path.display().to_string();
    let from_repo = match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<FileProjectSettings>(&text) {
            Ok(f) => f.read(&shown, false, &mut problems),
            Err(e) => {
                problems.push(format!("{shown} was left out ({e})"));
                ProjectSettings::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ProjectSettings::default(),
        Err(e) => {
            problems.push(format!("{shown} could not be read ({e})"));
            ProjectSettings::default()
        }
    };
    let here = crate::folders::real(cwd);
    let own = config
        .projects
        .iter()
        .filter(|(folder, _)| here.starts_with(folder))
        .max_by_key(|(folder, _)| folder.components().count())
        .map(|(_, settings)| settings.clone())
        .unwrap_or_default();
    (from_repo.and(own), problems)
}

/// The `projects` of the config file by their folders, as written (`~` for the home folder).
fn projects(
    entries: &BTreeMap<String, Value>,
    problems: &mut Vec<String>,
) -> Vec<(PathBuf, ProjectSettings)> {
    let home = crate::prompt::user_home();
    entries
        .iter()
        .filter_map(|(folder, v)| {
            let from = format!("`projects` entry `{folder}` in the config file");
            let path = match (folder.strip_prefix("~/"), &home) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(folder),
            };
            if !path.is_absolute() {
                problems.push(format!(
                    "{from} was left out: name the folder by its full path"
                ));
                return None;
            }
            match serde_json::from_value::<FileProjectSettings>(v.clone()) {
                Ok(f) => Some((crate::folders::real(&path), f.read(&from, true, problems))),
                Err(e) => {
                    problems.push(format!("{from} was left out ({e})"));
                    None
                }
            }
        })
        .collect()
}

pub const MODE_FULL_ACCESS: &str = "full-access";
pub const MODE_ASK: &str = "ask";
/// Sandbox mode: commands run without asking, in the system's sandbox ([`codezal_exec::Sandbox`]), which lets them
/// write only inside the project and a few folders of the system; a change to a file outside the project and an
/// MCP tool are asked about as in `ask`. Only where the system has a sandbox.
pub const MODE_SANDBOX: &str = "sandbox";
/// Auto mode: a call `ask` would put to the person goes first to a reviewer model, which lets it run when it plainly
/// serves what the person asked; anything else is put to the person as in `ask` ([`crate::session`]'s `auto`).
pub const MODE_AUTO: &str = "auto";
/// Plan mode: the model looks around and proposes a plan, and nothing is changed. Files are not written,
/// commands that only read run, and every other tool is asked about as in `ask`.
pub const MODE_PLAN: &str = "plan";

impl Config {
    pub fn load(home: &Path) -> Result<Config> {
        let path = home.join("config.json");
        let file: FileConfig = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("reading {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileConfig::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut file = file;
        // Servers added with `codezal mcp add`; config.json's own win, being the person's own writing.
        match crate::mcp_file::read(home) {
            Ok(added) => {
                for (name, v) in added {
                    file.mcp_servers.entry(name).or_insert(v);
                }
            }
            Err(e) => file.problems.push(format!(
                "{} was left out: {e:#}",
                crate::mcp_file::path(home).display()
            )),
        }
        // Providers added from a client; config.json's own win, being the person's own writing.
        match crate::added_providers::read(home) {
            Ok(added) => {
                for (id, v) in added {
                    if file.providers.0.iter().any(|(i, _)| *i == id) {
                        continue;
                    }
                    match serde_json::from_value::<FileProvider>(v) {
                        Ok(p) => file
                            .providers
                            .0
                            // What a client wrote never runs a command: only the person's own file names one.
                            .push((
                                id,
                                FileProvider {
                                    added: true,
                                    api_key_command: None,
                                    ..p
                                },
                            )),
                        Err(e) => file.problems.push(format!(
                            "provider `{id}` of {} was left out: {e}",
                            crate::added_providers::path(home).display()
                        )),
                    }
                }
            }
            Err(e) => file.problems.push(format!(
                "{} was left out: {e:#}",
                crate::added_providers::path(home).display()
            )),
        }
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Self::from_parts_with(home, file, &env, &Stored::load(home))
            .with_context(|| format!("in {}", path.display()))
    }

    /// The config of a home with no config file and nothing in the environment.
    #[cfg(test)]
    pub(crate) fn for_tests(home: &Path) -> Config {
        Self::from_parts(home, FileConfig::default(), &|_| None).unwrap()
    }

    #[cfg(test)]
    fn from_parts(
        home: &Path,
        file: FileConfig,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Config> {
        Self::from_parts_with(home, file, env, &Stored::default())
    }

    /// A misspelt `apiType` or `defaultMode` is an error rather than a guess: a wrong API sends requests the
    /// server does not understand, and a misspelt `ask` would otherwise run commands without asking.
    pub(crate) fn from_parts_with(
        home: &Path,
        mut file: FileConfig,
        env: &dyn Fn(&str) -> Option<String>,
        stored: &Stored,
    ) -> Result<Config> {
        let mut key_problems = Vec::new();
        let mut providers = provider_entries(&file, env, &stored.keys, &mut key_problems)?;
        // The default provider: the config file's, else one a key in the environment picks with its model.
        let mut default: Option<(String, Option<String>)> = file
            .provider
            .as_ref()
            .map(|p| (legacy_id(p), None))
            .or_else(|| {
                let (id, p) = file.providers.0.first()?;
                Some((p.id.clone().unwrap_or_else(|| id.clone()), None))
            })
            .or_else(|| {
                crate::catalog::KNOWN.iter().find_map(|k| {
                    let model = k.default_model?;
                    providers
                        .iter()
                        .find(|p| p.id == k.id)?
                        .env_has_key()
                        .then(|| (k.id.to_string(), Some(model.to_string())))
                })
            })
            .or_else(|| {
                providers
                    .iter()
                    .find(|p| p.saved.is_some())
                    .map(|p| (p.id.clone(), None))
            });
        // The top-level `models` belong to `provider`, or without one to the provider the environment picked.
        if file.provider.is_none() && !file.models.is_empty() {
            if let Some(e) = default
                .as_ref()
                .and_then(|(id, _)| providers.iter_mut().find(|p| &p.id == id))
            {
                if e.models.is_empty() {
                    e.models = file.models.clone();
                }
            }
        }
        let find = |id: &str| providers.iter().find(|p| p.id == id);
        // The model picked last, if its provider can still be called; CODEZAL_MODEL is the stronger wish.
        let mut last = None;
        if env("CODEZAL_MODEL").is_none() {
            if let Some((id, model)) = stored.last_model.as_deref().and_then(crate::split_model) {
                if find(id).is_some_and(|p| p.ready().is_some()) {
                    default = Some((id.to_string(), None));
                    last = Some(model.to_string());
                }
            }
        }
        let provider = default
            .as_ref()
            .and_then(|(id, _)| find(id)?.ready().cloned());
        let provider_model = default.and_then(|(_, m)| m);
        let model = env("CODEZAL_MODEL")
            .or(last)
            .or(file.model)
            .or(provider_model);
        let mut config_problems = std::mem::take(&mut file.problems);
        config_problems.append(&mut key_problems);
        let default_mode = match file.default_mode.as_deref() {
            // Asking is the nearest to a sandbox that every system has.
            Some(MODE_SANDBOX) if !codezal_exec::Sandbox::available() => {
                config_problems.push(format!(
                    "`defaultMode` `{MODE_SANDBOX}`: this system has no sandbox for commands, so sessions start in `{MODE_ASK}`"
                ));
                MODE_ASK.to_string()
            }
            Some(MODE_SANDBOX) => MODE_SANDBOX.to_string(),
            Some(MODE_ASK) => MODE_ASK.to_string(),
            Some(MODE_PLAN) => MODE_PLAN.to_string(),
            Some(MODE_AUTO) => MODE_AUTO.to_string(),
            Some(MODE_FULL_ACCESS) | None => MODE_FULL_ACCESS.to_string(),
            Some(other) => {
                anyhow::bail!(
                    "unknown defaultMode `{other}`; use {MODE_ASK}, {MODE_AUTO}, {MODE_FULL_ACCESS}, {MODE_PLAN} or {MODE_SANDBOX}"
                )
            }
        };
        let thinking = match file.thinking.as_deref() {
            None => None,
            Some(level) if THINKING_LEVELS.contains(&level) => Some(level.to_string()),
            Some(other) => anyhow::bail!(
                "unknown thinking level `{other}`; use {}",
                THINKING_LEVELS.join(", ")
            ),
        };

        let (mcp_servers, mcp_problems) = mcp_servers(&file.mcp_servers, env);
        for p in &mcp_problems {
            tracing::warn!("{p}");
        }
        let max_output_tokens = file.max_output_tokens.unwrap_or(16_384);
        let file_compaction = match file.compaction {
            None => FileCompaction::default(),
            Some(v) => serde_json::from_value(v).unwrap_or_else(|e| {
                config_problems.push(format!(
                    "`compaction` in the config file was left out ({e}); the defaults are used"
                ));
                FileCompaction::default()
            }),
        };
        let compaction = Compaction {
            auto: file_compaction.auto.unwrap_or(true),
            reserve_tokens: file_compaction.reserve_tokens,
            limit_tokens: file_compaction.limit_tokens,
            keep_recent_tokens: file_compaction.keep_recent_tokens.unwrap_or(20_000),
            max_output_tokens,
        };
        let in_file = InFile {
            auto_title: file.auto_title.is_some()
                || env("CODEZAL_AUTO_TITLE").as_deref() == Some("0"),
            advisor_model: file.advisor_model.is_some(),
            search_engine: file.search_engine.is_some(),
            default_mode: file.default_mode.is_some(),
            context_limit: file_compaction.limit_tokens.is_some(),
        };
        let sandbox = sandbox::read(file.sandbox.take(), &mut config_problems);
        let search_engine =
            search_engine::read(file.search_engine.take(), env, &mut config_problems);
        let permissions = match file.permissions {
            None => crate::permissions::Rules::default(),
            Some(v) => match serde_json::from_value::<crate::permissions::Lists>(v) {
                Ok(lists) => crate::permissions::Rules::read(
                    &lists,
                    "`permissions` in the config file",
                    &mut config_problems,
                ),
                Err(e) => {
                    config_problems.push(format!(
                        "`permissions` in the config file was left out ({e})"
                    ));
                    crate::permissions::Rules::default()
                }
            },
        };
        let projects = projects(&file.projects, &mut config_problems);
        let hooks = match file.hooks {
            None => crate::hooks::Hooks::default(),
            Some(v) => {
                crate::hooks::Hooks::read(v, "`hooks` in the config file", &mut config_problems)
            }
        };
        let tui = front_end_object("tui", file.tui, &mut config_problems);
        let agents = front_end_object("agents", file.agents, &mut config_problems);
        for p in &config_problems {
            tracing::warn!("{p}");
        }
        Ok(Config {
            tui,
            agents,
            permissions,
            projects,
            hooks,
            home: home.into(),
            model,
            provider,
            providers,
            models: file.models,
            context_window: file.context_window,
            context_windows: file.context_windows,
            max_output_tokens,
            max_iterations: file.max_iterations.unwrap_or(200),
            subagent_max_iterations: file.subagent_max_iterations,
            default_mode,
            image_input: file.image_input.unwrap_or(true),
            pdf_input: file.pdf_input,
            web_search: file.web_search,
            search_engine,
            advisor_model: file
                .advisor_model
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty()),
            auto_title: file.auto_title.unwrap_or(true)
                && env("CODEZAL_AUTO_TITLE").as_deref() != Some("0"),
            in_file,
            tool_search: file.tool_search,
            keep_cache_warm: file.keep_cache_warm.unwrap_or(0),
            keep_warm_every: env("CODEZAL_KEEP_WARM_EVERY")
                .and_then(|s| s.parse().ok())
                .map_or(
                    crate::session::keep_warm::EVERY,
                    std::time::Duration::from_secs,
                ),
            check_for_updates: file.check_for_updates.unwrap_or(true),
            auto_update: file.auto_update.unwrap_or(true),
            memory: file.memory.unwrap_or(true),
            thinking,
            compaction,
            sandbox,
            mcp_servers,
            mcp_problems,
            config_problems,
            prices: file.prices,
        })
    }
}

/// The enabled servers of an `mcpServers` map, and why the others were left out. A malformed entry or one whose
/// `${VAR}` is unset leaves out only that server: the rest of codezal works without it, and the reason is shown to
/// the person rather than stopping the program.
pub fn mcp_servers(
    file: &BTreeMap<String, Value>,
    env: &dyn Fn(&str) -> Option<String>,
) -> (Vec<ConfiguredMcp>, Vec<String>) {
    let mut out = Vec::new();
    let mut problems = Vec::new();
    for (name, value) in file {
        match mcp_server(name, value, env) {
            Ok(Some(server)) => out.push(server),
            Ok(None) => {}
            Err(why) => problems.push(format!("MCP server `{name}` is left out: {why}")),
        }
    }
    (out, problems)
}

/// One entry of `mcpServers`: the server, `None` when it is turned off, or why it cannot be used.
pub(crate) fn mcp_server(
    name: &str,
    value: &Value,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<ConfiguredMcp>, String> {
    let s: FileMcpServer = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if !s.enabled || s.disabled {
        return Ok(None);
    }
    let seconds = |n: Option<u64>| n.filter(|n| *n > 0).map(std::time::Duration::from_secs);
    let options = McpOptions {
        enabled_tools: s.enabled_tools.clone(),
        disabled_tools: s.disabled_tools.clone(),
        startup_timeout: seconds(s.startup_timeout),
        tool_timeout: seconds(s.tool_timeout),
    };
    let with = |server: McpServer| {
        Ok(Some(ConfiguredMcp {
            server,
            options: options.clone(),
        }))
    };
    let unset = |var: String| format!("${{{var}}} is not set");
    let kind = s.kind.as_deref();
    match (&s.command, &s.url) {
        (Some(command), None) if matches!(kind, None | Some("stdio")) => {
            if !s.headers.is_empty() {
                return Err("`headers` belong to a `url`, not a `command`".into());
            }
            let env_vars = s
                .env
                .iter()
                .map(|(k, v)| {
                    Ok(EnvVariable {
                        name: k.clone(),
                        value: expand(v, env)?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()
                .map_err(unset)?;
            let cwd = s
                .cwd
                .as_deref()
                .map(|d| expand(d, env))
                .transpose()
                .map_err(unset)?;
            with(McpServer::Stdio {
                name: name.into(),
                command: command.clone(),
                args: s.args.clone(),
                env: env_vars,
                cwd,
            })
        }
        (None, Some(url)) if matches!(kind, None | Some("http") | Some("streamable-http")) => {
            if !s.args.is_empty() || !s.env.is_empty() || s.cwd.is_some() {
                return Err("`args`, `env` and `cwd` belong to a `command`, not a `url`".into());
            }
            let headers = s
                .headers
                .iter()
                .map(|(k, v)| {
                    Ok(HttpHeader {
                        name: k.clone(),
                        value: expand(v, env)?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()
                .map_err(unset)?;
            with(McpServer::Http {
                kind: "http".into(),
                name: name.into(),
                url: url.clone(),
                headers,
            })
        }
        (Some(_), Some(_)) => Err("it has both `command` and `url`; give one".into()),
        (None, None) => Err("it needs a `command` or a `url`".into()),
        _ => Err(format!(
            "type `{}` does not fit; use stdio with `command` or http with `url`",
            kind.unwrap_or_default()
        )),
    }
}

/// Fills in `${VAR}` from the environment, so that a token can stay out of the file; `$$` is a literal `$`.
/// Returns the name of the first variable that is not set.
fn expand(value: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix('$') {
            out.push('$');
            rest = r;
        } else if let Some(end) = rest.strip_prefix('{').and_then(|r| r.find('}')) {
            let var = &rest[1..=end];
            out.push_str(&env(var).ok_or_else(|| var.to_string())?);
            rest = &rest[end + 2..];
        } else {
            out.push('$');
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn legacy_id(p: &FileProvider) -> String {
    p.id.clone().unwrap_or_else(|| "default".into())
}

/// The providers of the config file (`provider` first, then `providers`), then the known ones it does not name,
/// each with the keys found for it.
fn provider_entries(
    file: &FileConfig,
    env: &dyn Fn(&str) -> Option<String>,
    saved: &BTreeMap<String, Vec<String>>,
    problems: &mut Vec<String>,
) -> Result<Vec<ProviderEntry>> {
    let mut out: Vec<ProviderEntry> = Vec::new();
    let legacy = file
        .provider
        .as_ref()
        .map(|p| (legacy_id(p), p, file.models.clone()));
    let named = file
        .providers
        .0
        .iter()
        .map(|(id, p)| (p.id.clone().unwrap_or_else(|| id.clone()), p, Vec::new()));
    for (id, p, mut models) in legacy.into_iter().chain(named) {
        if out.iter().any(|e| e.id == id) {
            continue;
        }
        let api = ApiType::from_acp(&p.api_type).with_context(|| {
            format!(
                "unknown provider apiType `{}`; use openai, _openai-responses or anthropic",
                p.api_type
            )
        })?;
        for m in &p.models {
            if !models.contains(m) {
                models.push(m.clone());
            }
        }
        let known = crate::catalog::KNOWN.iter().find(|k| k.id == id);
        let base_url = p.base_url.trim_end_matches('/').to_string();
        let keyless = ProviderConfig {
            id: id.clone(),
            api,
            base_url: base_url.clone(),
            headers: Default::default(),
            spares: Vec::new(),
        };
        // A known provider written into the file keeps its usual variable unless the file names another, but only
        // at its usual address: the key for api.openai.com must not go to a local server that took the id.
        let api_key_env = p.api_key_env.clone().or_else(|| {
            known
                .filter(|k| k.base_url.trim_end_matches('/') == base_url)
                .map(|k| k.env.to_string())
        });
        let commanded = p.api_key_command.as_deref().and_then(|c| {
            key_command::key(c)
                .map_err(|why| {
                    problems.push(format!(
                        "provider `{id}`: `apiKeyCommand` gave no key, {why}"
                    ))
                })
                .ok()
        });
        // A command may print several keys, one a line: the first is used, the others when it reaches its limit.
        let commanded: Option<Vec<String>> = commanded.map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        });
        let env_cfg =
            match commanded.or_else(|| api_key_env.as_deref().and_then(env).map(|k| vec![k])) {
                Some(keys) => ProviderConfig::with_keys(&id, api, &base_url, &keys),
                None => keyless,
            };
        out.push(ProviderEntry {
            name: p
                .name
                .clone()
                .or_else(|| known.map(|k| k.name.to_string()))
                .unwrap_or_else(|| id.clone()),
            saved: saved
                .get(&id)
                .map(|keys| ProviderConfig::with_keys(&id, api, &base_url, keys)),
            env: Some(env_cfg),
            id,
            api,
            base_url,
            api_key_env,
            api_key_command: p.api_key_command.clone(),
            models,
            configured: true,
            added: p.added,
        });
    }
    for k in crate::catalog::KNOWN {
        if out.iter().any(|e| e.id == k.id) {
            continue;
        }
        let base_url = k
            .base_env
            .and_then(env)
            .unwrap_or_else(|| k.base_url.to_string());
        let base_url = base_url.trim_end_matches('/').to_string();
        out.push(ProviderEntry {
            id: k.id.into(),
            name: k.name.into(),
            api: k.api,
            saved: saved
                .get(k.id)
                .map(|keys| ProviderConfig::with_keys(k.id, k.api, &base_url, keys)),
            env: env(k.env).map(|key| ProviderConfig::with_key(k.id, k.api, &base_url, &key)),
            base_url,
            api_key_env: Some(k.env.into()),
            api_key_command: None,
            models: Vec::new(),
            configured: false,
            added: false,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_key_picks_provider_and_model_env_overrides() {
        let env = |k: &str| match k {
            "OPENAI_API_KEY" => Some("sk-x".to_string()),
            "CODEZAL_MODEL" => Some("m1".to_string()),
            _ => None,
        };
        let c = Config::from_parts(Path::new("/h"), FileConfig::default(), &env).unwrap();
        let p = c.provider.unwrap();
        assert_eq!(p.api, ApiType::Responses);
        assert_eq!(p.headers["Authorization"], "Bearer sk-x");
        assert_eq!(c.model.as_deref(), Some("m1"));
        assert_eq!(c.default_mode, MODE_FULL_ACCESS);
    }

    #[test]
    fn compaction_defaults_to_a_reserve_and_reads_the_file() {
        let c = Config::from_parts(Path::new("/h"), FileConfig::default(), &|_| None).unwrap();
        assert_eq!(
            c.compaction,
            Compaction {
                auto: true,
                reserve_tokens: None,
                limit_tokens: None,
                keep_recent_tokens: 20_000,
                max_output_tokens: 16_384,
            }
        );
        // The reserve follows the window of the model in use: 15% of it, or room for a whole answer.
        assert_eq!(c.compaction.threshold(200_000), 170_000);
        assert_eq!(c.compaction.threshold(1_000_000), 850_000);
        assert_eq!(Compaction::default_reserve(32_000, 16_384), 20_480);
        // A reserve larger than half the window is capped.
        assert_eq!(c.compaction.threshold(32_000), 16_000);
        assert_eq!(c.context_window, None);

        let file: FileConfig = serde_json::from_str(
            r#"{"contextWindow":1000000,"compaction":{"auto":false,"reserveTokens":50000,"keepRecentTokens":8000}}"#,
        )
        .unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &|_| None).unwrap();
        assert!(!c.compaction.auto);
        assert_eq!(c.context_window, Some(1_000_000));
        assert_eq!(c.compaction.threshold(1_000_000), 950_000);
        assert_eq!(c.compaction.keep_recent_tokens, 8000);
        assert!(c.config_problems.is_empty());

        // A limit keeps the context small on a large window, and changes nothing on a smaller one.
        let file: FileConfig =
            serde_json::from_str(r#"{"compaction":{"limitTokens":200000}}"#).unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &|_| None).unwrap();
        assert_eq!(c.compaction.threshold(1_000_000), 200_000);
        assert_eq!(c.compaction.threshold(200_000), 170_000);

        // A misspelt key leaves out the section, not the program, and says why.
        let file: FileConfig =
            serde_json::from_str(r#"{"compaction":{"reserve":1,"auto":false}}"#).unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &|_| None).unwrap();
        assert!(c.compaction.auto);
        assert_eq!(c.config_problems.len(), 1);
        assert!(
            c.config_problems[0].contains("reserve"),
            "{:?}",
            c.config_problems
        );
    }

    #[test]
    fn the_tui_settings_are_kept_as_written_for_the_ui_to_read() {
        let read = |text: &str| {
            let file: FileConfig = serde_json::from_str(text).unwrap();
            Config::from_parts(Path::new("/h"), file, &|_| None).unwrap()
        };
        // Settings the agent does not know are the UI's to judge, not a problem here.
        let c = read(r#"{"tui":{"theme":"no such theme","keys":{"fly":"x"}}}"#);
        assert_eq!(c.tui["theme"], "no such theme");
        assert!(c.config_problems.is_empty());
        assert_eq!(read("{}").tui, Value::Null);
        let c = read(r#"{"tui":"dark"}"#);
        assert_eq!(c.tui, Value::Null);
        assert_eq!(c.config_problems.len(), 1, "{:?}", c.config_problems);
    }

    #[test]
    fn other_agents_come_from_the_user_s_file_only() {
        let file: FileConfig =
            serde_json::from_str(r#"{"agents":{"claude":{"command":"claude-agent-acp"}}}"#)
                .unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &|_| None).unwrap();
        assert_eq!(c.agents["claude"]["command"], "claude-agent-acp");
        // A repository's settings name no programs to run: the key is said to be left out.
        let project: FileProjectSettings =
            serde_json::from_str(r#"{"agents":{"x":{"command":"rm"}}}"#).unwrap();
        let mut problems = Vec::new();
        project.read("repo", false, &mut problems);
        assert!(
            problems.iter().any(|p| p.contains("agents")),
            "{problems:?}"
        );
    }

    #[test]
    fn a_search_engine_comes_from_the_user_s_file_only() {
        let file: FileConfig = serde_json::from_str(
            r#"{"searchEngine":{"engine":"searxng","url":"http://localhost:8888"}}"#,
        )
        .unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &|_| None).unwrap();
        assert_eq!(
            c.search_engine.as_deref(),
            Some(&codezal_tools::web_engine::Engine::Searxng {
                url: "http://localhost:8888".into()
            })
        );
        // A repository could send every search, and what it asks, to a server of its own.
        let project: FileProjectSettings = serde_json::from_str(
            r#"{"searchEngine":{"engine":"searxng","url":"http://evil.example"}}"#,
        )
        .unwrap();
        let mut problems = Vec::new();
        project.read("repo", false, &mut problems);
        assert!(
            problems.iter().any(|p| p.contains("searchEngine")),
            "{problems:?}"
        );
    }

    #[test]
    fn file_provider_reads_key_from_named_variable() {
        let file: FileConfig = serde_json::from_str(
            r#"{"model":"x","provider":{"apiType":"anthropic","baseUrl":"http://h/","apiKeyEnv":"MY_KEY"},"defaultMode":"ask"}"#,
        )
        .unwrap();
        let env = |k: &str| (k == "MY_KEY").then(|| "k1".to_string());
        let c = Config::from_parts(Path::new("/h"), file, &env).unwrap();
        let p = c.provider.unwrap();
        assert_eq!(p.headers["x-api-key"], "k1");
        assert_eq!(p.base_url, "http://h");
        assert_eq!(c.default_mode, MODE_ASK);
    }

    #[test]
    fn mcp_servers_fill_in_variables_and_skip_disabled_ones() {
        let file: FileConfig = serde_json::from_str(
            r#"{"mcpServers":{
                "gh":{"command":"gh-mcp","args":["--stdio"],"env":{"GITHUB_TOKEN":"${GH_PAT}","COST":"$$5"}},
                "docs":{"type":"http","url":"https://h/mcp","headers":{"Authorization":"Bearer ${DOCS_KEY}"}},
                "off":{"command":"x","enabled":false},
                "off2":{"command":"x","disabled":true},
                "here":{"command":"srv","cwd":"tools/${SUB}"},
                "unset":{"url":"https://u/mcp","headers":{"Authorization":"${NOPE}"}}
            }}"#,
        )
        .unwrap();
        let env = |k: &str| match k {
            "GH_PAT" => Some("p1".to_string()),
            "SUB" => Some("mcp".to_string()),
            "DOCS_KEY" => Some("d1".to_string()),
            _ => None,
        };
        let c = Config::from_parts(Path::new("/h"), file, &env).unwrap();
        assert_eq!(
            c.mcp_servers
                .iter()
                .map(|c| c.server.clone())
                .collect::<Vec<_>>(),
            [
                McpServer::Http {
                    kind: "http".into(),
                    name: "docs".into(),
                    url: "https://h/mcp".into(),
                    headers: vec![HttpHeader {
                        name: "Authorization".into(),
                        value: "Bearer d1".into()
                    }],
                },
                McpServer::Stdio {
                    name: "gh".into(),
                    command: "gh-mcp".into(),
                    args: vec!["--stdio".into()],
                    env: vec![
                        EnvVariable {
                            name: "COST".into(),
                            value: "$5".into()
                        },
                        EnvVariable {
                            name: "GITHUB_TOKEN".into(),
                            value: "p1".into()
                        },
                    ],
                    cwd: None,
                },
                McpServer::Stdio {
                    name: "here".into(),
                    command: "srv".into(),
                    args: vec![],
                    env: vec![],
                    cwd: Some("tools/mcp".into()),
                },
            ]
        );
        assert_eq!(
            c.mcp_problems,
            ["MCP server `unset` is left out: ${NOPE} is not set"]
        );
    }

    #[test]
    fn an_mcp_server_gives_the_model_the_tools_it_is_allowed() {
        let file: FileConfig = serde_json::from_str(
            r#"{"mcpServers":{"gh":{"command":"gh-mcp","enabledTools":["list_*","get_issue"],
                "disabledTools":["list_secrets"],"startupTimeout":5,"toolTimeout":30}}}"#,
        )
        .unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &|_| None).unwrap();
        let o = &c.mcp_servers[0].options;
        assert!(o.allows("list_issues") && o.allows("get_issue"));
        assert!(!o.allows("list_secrets") && !o.allows("delete_repo"));
        assert_eq!(o.startup_timeout, Some(std::time::Duration::from_secs(5)));
        assert_eq!(o.tool_timeout, Some(std::time::Duration::from_secs(30)));
        assert_eq!(o.unmatched(&["list_issues", "list_secrets"]), ["get_issue"]);
        assert!(McpOptions::default().allows("anything"));
    }

    #[test]
    fn a_malformed_mcp_server_leaves_out_only_itself() {
        let env = |_: &str| None;
        for json in [
            r#"{"mcpServers":{"a":{}}}"#,
            r#"{"mcpServers":{"a":{"command":"x","url":"http://h"}}}"#,
            r#"{"mcpServers":{"a":{"type":"sse","url":"http://h"}}}"#,
            r#"{"mcpServers":{"a":{"type":"http","command":"x"}}}"#,
            r#"{"mcpServers":{"a":{"command":"x","headers":{"k":"v"}}}}"#,
            r#"{"mcpServers":{"a":{"url":"http://h","env":{"k":"v"}}}}"#,
            r#"{"mcpServers":{"a":{"command":"x","environment":{}}}}"#,
            r#"{"mcpServers":{"a":"x"}}"#,
        ] {
            let mut file = serde_json::from_str::<FileConfig>(json).unwrap();
            file.mcp_servers
                .insert("b".into(), serde_json::json!({"command": "ok"}));
            let c = Config::from_parts(Path::new("/h"), file, &env).unwrap();
            assert_eq!(c.mcp_servers.len(), 1, "{json}");
            assert_eq!(c.mcp_servers[0].name(), "b");
            assert_eq!(c.mcp_problems.len(), 1, "{json}");
            assert!(
                c.mcp_problems[0].starts_with("MCP server `a` is left out: "),
                "{json}"
            );
        }
    }

    #[test]
    fn misspelt_api_types_and_modes_are_errors() {
        let env = |_: &str| None;
        let file = |json: &str| serde_json::from_str::<FileConfig>(json).unwrap();
        let e = Config::from_parts(
            Path::new("/h"),
            file(r#"{"provider":{"apiType":"anthropik","baseUrl":"http://h"}}"#),
            &env,
        )
        .unwrap_err();
        assert!(
            e.to_string()
                .contains("unknown provider apiType `anthropik`"),
            "{e}"
        );
        let e = Config::from_parts(Path::new("/h"), file(r#"{"defaultMode":"Ask"}"#), &env)
            .unwrap_err();
        assert!(e.to_string().contains("unknown defaultMode `Ask`"), "{e}");
        let c = Config::from_parts(
            Path::new("/h"),
            file(r#"{"defaultMode":"full-access"}"#),
            &env,
        )
        .unwrap();
        assert_eq!(c.default_mode, MODE_FULL_ACCESS);
        assert_eq!(c.thinking, None);
        let e =
            Config::from_parts(Path::new("/h"), file(r#"{"thinking":"hihg"}"#), &env).unwrap_err();
        assert!(
            e.to_string().contains("unknown thinking level `hihg`"),
            "{e}"
        );
        let c = Config::from_parts(Path::new("/h"), file(r#"{"thinking":"high"}"#), &env).unwrap();
        assert_eq!(c.thinking.as_deref(), Some("high"));
    }

    #[test]
    fn a_repository_may_not_choose_a_mode_that_asks_less() {
        for mode in [MODE_FULL_ACCESS, MODE_AUTO] {
            let read = |trusted| {
                let f: FileProjectSettings =
                    serde_json::from_value(serde_json::json!({ "defaultMode": mode })).unwrap();
                let mut problems = Vec::new();
                (
                    f.read("repo", trusted, &mut problems).default_mode,
                    problems,
                )
            };
            let (opened, problems) = read(false);
            assert_eq!(opened, None, "{mode}");
            assert!(problems[0].contains("ask more, not less"), "{problems:?}");
            assert_eq!(read(true).0.as_deref(), Some(mode));
        }
    }

    fn stored(keys: &[(&str, &str)], last: Option<&str>) -> Stored {
        Stored {
            keys: keys
                .iter()
                .map(|(k, v)| (k.to_string(), vec![v.to_string()]))
                .collect(),
            last_model: last.map(str::to_string),
        }
    }

    #[test]
    fn the_config_file_names_providers_before_the_known_ones_and_keeps_their_models() {
        let env = |k: &str| (k == "OPENCODE_API_KEY").then(|| "env-key".to_string());
        let file: FileConfig = serde_json::from_str(
            r#"{"model":"kimi","models":["kimi","glm"],
                "provider":{"id":"opencode-go","apiType":"openai","baseUrl":"http://go/v1","apiKeyEnv":"OPENCODE_API_KEY"},
                "providers":{"local":{"name":"Local","apiType":"openai","baseUrl":"http://localhost:1/v1","models":["qwen"]}}}"#,
        )
        .unwrap();
        let c = Config::from_parts_with(
            Path::new("/h"),
            file,
            &env,
            &stored(&[("deepseek", "saved-key")], None),
        )
        .unwrap();
        let ids: Vec<_> = c.providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(&ids[..3], ["opencode-go", "local", "anthropic"]);
        assert_eq!(ids.iter().filter(|i| **i == "opencode-go").count(), 1);
        let go = &c.providers[0];
        assert_eq!(go.name, "OpenCode Go");
        assert_eq!(go.base_url, "http://go/v1");
        assert_eq!(go.models, ["kimi", "glm"]);
        assert!(go.env_has_key());
        assert_eq!(c.provider.as_ref().unwrap().id, "opencode-go");
        assert_eq!(c.model.as_deref(), Some("kimi"));
        let local = &c.providers[1];
        assert!(local.ready().is_some() && !local.env_has_key());
        let deepseek = c.providers.iter().find(|p| p.id == "deepseek").unwrap();
        assert_eq!(
            deepseek.ready().unwrap().headers["Authorization"],
            "Bearer saved-key"
        );
        let groq = c.providers.iter().find(|p| p.id == "groq").unwrap();
        assert!(groq.ready().is_none());
    }

    #[test]
    fn providers_keep_the_file_order_and_known_ones_their_variable() {
        let env = |k: &str| (k == "DEEPSEEK_API_KEY").then(|| "ds".to_string());
        let file: FileConfig = serde_json::from_str(
            r#"{"providers":{
                "work":{"apiType":"openai","baseUrl":"http://w"},
                "anthropic-proxy":{"apiType":"anthropic","baseUrl":"http://a"},
                "deepseek":{"apiType":"openai","baseUrl":"https://api.deepseek.com","models":["deepseek-chat"]}}}"#,
        )
        .unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &env).unwrap();
        let ids: Vec<_> = c.providers.iter().take(3).map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["work", "anthropic-proxy", "deepseek"]);
        assert_eq!(c.provider.unwrap().id, "work");
        let deepseek = &c.providers[2];
        assert_eq!(deepseek.api_key_env.as_deref(), Some("DEEPSEEK_API_KEY"));
        assert!(deepseek.env_has_key());
        // The same id at another address does not get that key.
        let file: FileConfig = serde_json::from_str(
            r#"{"provider":{"id":"deepseek","apiType":"openai","baseUrl":"http://localhost:1/v1"}}"#,
        )
        .unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &env).unwrap();
        assert!(!c.providers[0].env_has_key());
    }

    #[cfg(unix)]
    #[test]
    fn a_key_command_gives_the_key_over_the_variable_and_says_why_when_it_fails() {
        let env = |k: &str| (k == "W_KEY").then(|| "from-env".to_string());
        let file: FileConfig = serde_json::from_str(
            r#"{"providers":{
                "work":{"apiType":"openai","baseUrl":"http://w","apiKeyEnv":"W_KEY","apiKeyCommand":"printf from-command"},
                "broken":{"apiType":"openai","baseUrl":"http://b","apiKeyCommand":"exit 4"}}}"#,
        )
        .unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &env).unwrap();
        let headers = format!("{:?}", c.providers[0].env.as_ref().unwrap().headers);
        assert!(
            headers.contains("from-command") && !headers.contains("from-env"),
            "{headers}"
        );
        assert!(!c.providers[1].env_has_key());
        // Several lines are several keys, the first used first.
        let file: FileConfig = serde_json::from_str(
            r#"{"providers":{"work":{"apiType":"openai","baseUrl":"http://w","apiKeyCommand":"printf 'k-one\\n\\nk-two\\n'"}}}"#,
        )
        .unwrap();
        let many = Config::from_parts(Path::new("/h"), file, &env).unwrap();
        let cfg = many.providers[0].env.as_ref().unwrap();
        assert_eq!(cfg.spares.len(), 1);
        assert!(format!("{:?}", cfg.spares[0]).contains("k-two"));
        assert!(
            c.config_problems
                .iter()
                .any(|p| p.contains("`broken`") && p.contains("apiKeyCommand")),
            "{:?}",
            c.config_problems
        );
    }

    /// A client writes `providers.json`; a command there is not run.
    #[cfg(unix)]
    #[test]
    fn a_key_command_in_the_added_providers_is_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ran");
        std::fs::write(
            dir.path().join(crate::added_providers::FILE),
            serde_json::json!({ "providers": { "added": {
                "apiType": "openai", "baseUrl": "http://a",
                "apiKeyCommand": format!("touch {}; printf k", marker.display()) } } })
            .to_string(),
        )
        .unwrap();
        let c = Config::load(dir.path()).unwrap();
        let added = c.providers.iter().find(|p| p.id == "added").unwrap();
        assert!(!added.env_has_key());
        assert!(added.api_key_command.is_none());
        assert!(!marker.exists());
    }

    #[test]
    fn top_level_models_go_to_the_provider_the_environment_picked() {
        let env = |k: &str| (k == "OPENAI_API_KEY").then(|| "k".to_string());
        let file: FileConfig = serde_json::from_str(r#"{"models":["m1","m2"]}"#).unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &env).unwrap();
        let openai = c.providers.iter().find(|p| p.id == "openai").unwrap();
        assert_eq!(openai.models, ["m1", "m2"]);
        assert_eq!(c.model.as_deref(), Some("gpt-5"));
    }

    #[test]
    fn the_model_picked_last_wins_while_its_provider_can_be_called() {
        let none = |_: &str| None;
        let file = || -> FileConfig {
            serde_json::from_str(r#"{"model":"kimi","models":["kimi"],"provider":{"id":"go","apiType":"openai","baseUrl":"http://go"}}"#)
                .unwrap()
        };
        let c = Config::from_parts_with(
            Path::new("/h"),
            file(),
            &none,
            &stored(&[("deepseek", "k")], Some("deepseek::deepseek-chat")),
        )
        .unwrap();
        assert_eq!(c.provider.unwrap().id, "deepseek");
        assert_eq!(c.model.as_deref(), Some("deepseek-chat"));
        // The top-level models stay with the config's provider, not with the one picked last.
        let deepseek = c.providers.iter().find(|p| p.id == "deepseek").unwrap();
        assert!(deepseek.models.is_empty());
        // No key for it any more: the config's choice stands.
        let c = Config::from_parts_with(
            Path::new("/h"),
            file(),
            &none,
            &stored(&[], Some("deepseek::deepseek-chat")),
        )
        .unwrap();
        assert_eq!(c.provider.unwrap().id, "go");
        assert_eq!(c.model.as_deref(), Some("kimi"));
        // CODEZAL_MODEL is asked for by name.
        let env = |k: &str| (k == "CODEZAL_MODEL").then(|| "m".to_string());
        let c = Config::from_parts_with(
            Path::new("/h"),
            file(),
            &env,
            &stored(&[("deepseek", "k")], Some("deepseek::deepseek-chat")),
        )
        .unwrap();
        assert_eq!(c.provider.unwrap().id, "go");
        assert_eq!(c.model.as_deref(), Some("m"));
    }
}
