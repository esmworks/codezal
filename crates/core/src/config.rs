//! Settings: `<home>/config.json` plus environment variables.
//!
//! A client may configure providers over ACP (`providers/set`); that always wins. Without one, a provider is
//! taken from the config file or from a well-known API key variable, so `codezal` also works on its own. The key
//! itself is read from the environment into memory and never written anywhere.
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

#[derive(Debug, Clone)]
pub struct Config {
    pub home: PathBuf,
    /// Model used when neither the session nor the client picked one.
    pub model: Option<String>,
    /// Provider used when the client configured none.
    pub provider: Option<ProviderConfig>,
    /// Models offered in the session's model selector.
    pub models: Vec<String>,
    pub context_window: u64,
    pub max_output_tokens: u32,
    /// Model calls allowed in one turn before it stops with `max_turn_requests`.
    pub max_iterations: u32,
    /// `full-access` or `ask`.
    pub default_mode: String,
    /// Whether the model takes images. Off for models that reject them: an image in the history would make
    /// every later request fail.
    pub image_input: bool,
    /// How hard models think (`low`, `medium`, `high`, `xhigh`, `max`); `None` leaves it to each model's
    /// default.
    pub thinking: Option<String>,
    pub compaction: Compaction,
    /// MCP servers from the config file, with `${VAR}` references already filled in.
    pub mcp_servers: Vec<McpServer>,
    /// Why servers of the config file were left out, for the client to show.
    pub mcp_problems: Vec<String>,
    /// Other settings of the config file that were left out and why, for the client to show.
    pub config_problems: Vec<String>,
}

/// When the history is summarised to free context, and how much of it is kept as it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Compaction {
    /// Whether it happens on its own as the context fills; off, it still happens when the provider refuses a
    /// request as too long, and when the user asks.
    pub auto: bool,
    /// Context left free: compaction starts once the context passes the window minus this.
    pub reserve_tokens: u64,
    /// About how much of the newest history stays as it is.
    pub keep_recent_tokens: u64,
}

impl Compaction {
    /// The default headroom: room for a full answer and the tool output that may follow it, and at least 15% of
    /// the window, since the context is measured only at each answer and estimated in between.
    pub fn default_reserve(context_window: u64, max_output_tokens: u32) -> u64 {
        (context_window * 15 / 100).max(u64::from(max_output_tokens) + 4096)
    }

    /// The context size from which compaction starts. The reserve never takes more than half the window, so a
    /// large one on a small window still leaves a conversation room to grow.
    pub fn threshold(&self, context_window: u64) -> u64 {
        context_window - self.reserve_tokens.min(context_window / 2)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileCompaction {
    auto: Option<bool>,
    reserve_tokens: Option<u64>,
    keep_recent_tokens: Option<u64>,
}

/// The `thinking` levels: the effort levels Anthropic models take; OpenAI's APIs get the nearest they know.
pub const THINKING_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileConfig {
    model: Option<String>,
    #[serde(default)]
    models: Vec<String>,
    provider: Option<FileProvider>,
    context_window: Option<u64>,
    max_output_tokens: Option<u32>,
    max_iterations: Option<u32>,
    default_mode: Option<String>,
    image_input: Option<bool>,
    thinking: Option<String>,
    /// Read on its own, so that a mistake in it leaves out only these settings rather than stopping codezal.
    compaction: Option<Value>,
    /// Read entry by entry, so that one malformed server leaves out only itself.
    #[serde(default)]
    mcp_servers: BTreeMap<String, Value>,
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
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileProvider {
    #[serde(default)]
    id: Option<String>,
    api_type: String,
    base_url: String,
    /// Name of the environment variable holding the key; the key itself never goes in the file.
    api_key_env: Option<String>,
}

pub const MODE_FULL_ACCESS: &str = "full-access";
pub const MODE_ASK: &str = "ask";

impl Config {
    pub fn load(home: &Path) -> Result<Config> {
        let path = home.join("config.json");
        let file: FileConfig = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("reading {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileConfig::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        Self::from_parts(home, file, &|k| {
            std::env::var(k).ok().filter(|v| !v.is_empty())
        })
        .with_context(|| format!("in {}", path.display()))
    }

    /// A misspelt `apiType` or `defaultMode` is an error rather than a guess: a wrong API sends requests the
    /// server does not understand, and a misspelt `ask` would otherwise run commands without asking.
    fn from_parts(
        home: &Path,
        file: FileConfig,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Config> {
        let (provider, provider_model) = match &file.provider {
            Some(p) => {
                let api = ApiType::from_acp(&p.api_type).with_context(|| {
                    format!(
                        "unknown provider apiType `{}`; use openai, _openai-responses or anthropic",
                        p.api_type
                    )
                })?;
                let key = p.api_key_env.as_deref().and_then(env);
                let id = p.id.clone().unwrap_or_else(|| "default".into());
                let cfg = match key {
                    Some(k) => ProviderConfig::with_key(&id, api, &p.base_url, &k),
                    None => ProviderConfig {
                        id,
                        api,
                        base_url: p.base_url.trim_end_matches('/').into(),
                        headers: Default::default(),
                    },
                };
                (Some(cfg), None)
            }
            None => match provider_from_env(env) {
                Some((cfg, model)) => (Some(cfg), Some(model)),
                None => (None, None),
            },
        };
        let model = env("CODEZAL_MODEL").or(file.model).or(provider_model);
        let default_mode = match file.default_mode.as_deref() {
            Some(MODE_ASK) => MODE_ASK.to_string(),
            Some(MODE_FULL_ACCESS) | None => MODE_FULL_ACCESS.to_string(),
            Some(other) => {
                anyhow::bail!("unknown defaultMode `{other}`; use {MODE_ASK} or {MODE_FULL_ACCESS}")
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
        let context_window = file.context_window.unwrap_or(200_000);
        let max_output_tokens = file.max_output_tokens.unwrap_or(16_384);
        let mut config_problems = Vec::new();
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
            reserve_tokens: file_compaction
                .reserve_tokens
                .unwrap_or_else(|| Compaction::default_reserve(context_window, max_output_tokens)),
            keep_recent_tokens: file_compaction.keep_recent_tokens.unwrap_or(20_000),
        };
        for p in &config_problems {
            tracing::warn!("{p}");
        }
        Ok(Config {
            home: home.into(),
            model,
            provider,
            models: file.models,
            context_window,
            max_output_tokens,
            max_iterations: file.max_iterations.unwrap_or(200),
            default_mode,
            image_input: file.image_input.unwrap_or(true),
            thinking,
            compaction,
            mcp_servers,
            mcp_problems,
            config_problems,
        })
    }
}

/// The enabled servers of an `mcpServers` map, and why the others were left out. A malformed entry or one whose
/// `${VAR}` is unset leaves out only that server: the rest of codezal works without it, and the reason is shown to
/// the person rather than stopping the program.
pub fn mcp_servers(
    file: &BTreeMap<String, Value>,
    env: &dyn Fn(&str) -> Option<String>,
) -> (Vec<McpServer>, Vec<String>) {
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
fn mcp_server(
    name: &str,
    value: &Value,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<McpServer>, String> {
    let s: FileMcpServer = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if !s.enabled || s.disabled {
        return Ok(None);
    }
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
            Ok(Some(McpServer::Stdio {
                name: name.into(),
                command: command.clone(),
                args: s.args.clone(),
                env: env_vars,
                cwd,
            }))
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
            Ok(Some(McpServer::Http {
                kind: "http".into(),
                name: name.into(),
                url: url.clone(),
                headers,
            }))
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

/// The first well-known key found decides the provider, with a default model for it.
fn provider_from_env(env: &dyn Fn(&str) -> Option<String>) -> Option<(ProviderConfig, String)> {
    if let Some(k) = env("ANTHROPIC_API_KEY") {
        let base = env("ANTHROPIC_BASE_URL").unwrap_or_else(|| "https://api.anthropic.com".into());
        return Some((
            ProviderConfig::with_key("anthropic", ApiType::Anthropic, &base, &k),
            "claude-sonnet-5-5".into(),
        ));
    }
    if let Some(k) = env("OPENAI_API_KEY") {
        let base = env("OPENAI_BASE_URL").unwrap_or_else(|| "https://api.openai.com/v1".into());
        return Some((
            ProviderConfig::with_key("openai", ApiType::Responses, &base, &k),
            "gpt-5".into(),
        ));
    }
    if let Some(k) = env("OPENROUTER_API_KEY") {
        return Some((
            ProviderConfig::with_key(
                "openrouter",
                ApiType::Chat,
                "https://openrouter.ai/api/v1",
                &k,
            ),
            "openrouter/auto".into(),
        ));
    }
    None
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
                reserve_tokens: 30_000,
                keep_recent_tokens: 20_000
            }
        );
        assert_eq!(c.compaction.threshold(200_000), 170_000);
        // A small window keeps room for a whole answer; a reserve larger than half the window is capped.
        assert_eq!(Compaction::default_reserve(32_000, 16_384), 20_480);
        assert_eq!(c.compaction.threshold(40_000), 20_000);

        let file: FileConfig = serde_json::from_str(
            r#"{"contextWindow":1000000,"compaction":{"auto":false,"reserveTokens":50000,"keepRecentTokens":8000}}"#,
        )
        .unwrap();
        let c = Config::from_parts(Path::new("/h"), file, &|_| None).unwrap();
        assert!(!c.compaction.auto);
        assert_eq!(c.compaction.threshold(c.context_window), 950_000);
        assert_eq!(c.compaction.keep_recent_tokens, 8000);
        assert!(c.config_problems.is_empty());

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
            c.mcp_servers,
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
}
