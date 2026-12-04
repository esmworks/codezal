//! Settings: `<home>/config.json` plus environment variables.
//!
//! A client may configure providers over ACP (`providers/set`); that always wins. Without one, a provider is
//! taken from the config file or from a well-known API key variable, so `codezal` also works on its own. The key
//! itself is read from the environment into memory and never written anywhere.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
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
}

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
        })
    }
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
    }
}
