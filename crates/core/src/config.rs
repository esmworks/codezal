//! Settings: `<home>/config.json` plus environment variables.
//!
//! A client may configure providers over ACP (`providers/set`); that always wins. Without one, a provider is
//! taken from the config file or from a well-known API key variable, so `codezal` also works on its own. The key
//! itself is read from the environment into memory and never written anywhere.
//!
//! MCP servers listed under `mcpServers` join every session, next to those an ACP client names. Only this file
//! is read for them, never a file in the repository being worked on: a server is a program codezal starts, and
//! a repository should not be able to make codezal run one by being opened.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use codezal_protocol::{EnvVariable, HttpHeader, McpServer};
use codezal_providers::{ApiType, ProviderConfig};
use serde::Deserialize;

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
    /// MCP servers from the config file, with `${VAR}` references already filled in.
    pub mcp_servers: Vec<McpServer>,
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
    #[serde(default)]
    mcp_servers: BTreeMap<String, FileMcpServer>,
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
    #[serde(default = "yes")]
    enabled: bool,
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
        let mcp_servers = mcp_servers(&file.mcp_servers, env)?;
        Ok(Config {
            home: home.into(),
            model,
            provider,
            models: file.models,
            context_window: file.context_window.unwrap_or(200_000),
            max_output_tokens: file.max_output_tokens.unwrap_or(16_384),
            max_iterations: file.max_iterations.unwrap_or(200),
            default_mode,
            image_input: file.image_input.unwrap_or(true),
            thinking,
            mcp_servers,
        })
    }
}

/// The enabled servers of `mcpServers`. A malformed entry is an error, like a misspelt `apiType`. A server
/// whose `${VAR}` is unset is left out with a warning instead: the rest of codezal works without it, and the
/// variable may simply not be exported in this shell.
fn mcp_servers(
    file: &BTreeMap<String, FileMcpServer>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<McpServer>> {
    let mut out = Vec::new();
    for (name, s) in file {
        let kind = s.kind.as_deref();
        let server = match (&s.command, &s.url) {
            (Some(command), None) if matches!(kind, None | Some("stdio")) => {
                let env_vars = s
                    .env
                    .iter()
                    .map(|(k, v)| Ok(EnvVariable { name: k.clone(), value: expand(v, env)? }))
                    .collect::<Result<Vec<_>, String>>();
                env_vars.map(|env| McpServer::Stdio {
                    name: name.clone(),
                    command: command.clone(),
                    args: s.args.clone(),
                    env,
                })
            }
            (None, Some(url)) if matches!(kind, None | Some("http") | Some("streamable-http")) => {
                if !s.args.is_empty() || !s.env.is_empty() {
                    anyhow::bail!("MCP server `{name}`: `args` and `env` belong to a `command`, not a `url`");
                }
                let headers = s
                    .headers
                    .iter()
                    .map(|(k, v)| Ok(HttpHeader { name: k.clone(), value: expand(v, env)? }))
                    .collect::<Result<Vec<_>, String>>();
                headers.map(|headers| McpServer::Http {
                    kind: "http".into(),
                    name: name.clone(),
                    url: url.clone(),
                    headers,
                })
            }
            (Some(_), Some(_)) => {
                anyhow::bail!("MCP server `{name}` has both `command` and `url`; give one")
            }
            (None, None) => anyhow::bail!("MCP server `{name}` needs a `command` or a `url`"),
            _ => anyhow::bail!(
                "MCP server `{name}`: type `{}` does not fit; use stdio with `command` or http with `url`",
                kind.unwrap_or_default()
            ),
        };
        if s.command.is_some() && !s.headers.is_empty() {
            anyhow::bail!("MCP server `{name}`: `headers` belong to a `url`, not a `command`");
        }
        if !s.enabled {
            continue;
        }
        match server {
            Ok(server) => out.push(server),
            Err(var) => tracing::warn!("MCP server `{name}` is left out: ${{{var}}} is not set"),
        }
    }
    Ok(out)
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
                "unset":{"url":"https://u/mcp","headers":{"Authorization":"${NOPE}"}}
            }}"#,
        )
        .unwrap();
        let env = |k: &str| match k {
            "GH_PAT" => Some("p1".to_string()),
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
                },
            ]
        );
    }

    #[test]
    fn malformed_mcp_servers_are_errors() {
        let env = |_: &str| None;
        for json in [
            r#"{"mcpServers":{"a":{}}}"#,
            r#"{"mcpServers":{"a":{"command":"x","url":"http://h"}}}"#,
            r#"{"mcpServers":{"a":{"type":"sse","url":"http://h"}}}"#,
            r#"{"mcpServers":{"a":{"type":"http","command":"x"}}}"#,
            r#"{"mcpServers":{"a":{"command":"x","headers":{"k":"v"}}}}"#,
            r#"{"mcpServers":{"a":{"url":"http://h","env":{"k":"v"}}}}"#,
        ] {
            let file = serde_json::from_str::<FileConfig>(json).unwrap();
            assert!(
                Config::from_parts(Path::new("/h"), file, &env).is_err(),
                "{json}"
            );
        }
        assert!(serde_json::from_str::<FileConfig>(
            r#"{"mcpServers":{"a":{"command":"x","environment":{}}}}"#
        )
        .is_err());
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
