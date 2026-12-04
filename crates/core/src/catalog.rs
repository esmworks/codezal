//! Providers codezal knows how to reach without any configuration: a client lists them so that connecting one
//! takes only its key. A provider of the same id in `config.json` replaces the one here.

use codezal_providers::ApiType;

pub struct Known {
    pub id: &'static str,
    pub name: &'static str,
    pub api: ApiType,
    pub base_url: &'static str,
    /// The variable its key is read from.
    pub env: &'static str,
    /// A variable that moves it to another address, such as a proxy.
    pub base_env: Option<&'static str>,
    /// The model used when this provider is chosen by its variable alone and nothing names one.
    pub default_model: Option<&'static str>,
}

/// In the order a key in the environment picks the provider to use when the config names none.
pub const KNOWN: &[Known] = &[
    Known {
        id: "anthropic",
        name: "Anthropic",
        api: ApiType::Anthropic,
        base_url: "https://api.anthropic.com",
        env: "ANTHROPIC_API_KEY",
        base_env: Some("ANTHROPIC_BASE_URL"),
        default_model: Some("claude-sonnet-5-5"),
    },
    Known {
        id: "openai",
        name: "OpenAI",
        api: ApiType::Responses,
        base_url: "https://api.openai.com/v1",
        env: "OPENAI_API_KEY",
        base_env: Some("OPENAI_BASE_URL"),
        default_model: Some("gpt-5"),
    },
    Known {
        id: "openrouter",
        name: "OpenRouter",
        api: ApiType::Chat,
        base_url: "https://openrouter.ai/api/v1",
        env: "OPENROUTER_API_KEY",
        base_env: None,
        default_model: Some("openrouter/auto"),
    },
    Known {
        id: "opencode-go",
        name: "OpenCode Go",
        api: ApiType::Chat,
        base_url: "https://opencode.ai/inference/go/openai/v1",
        env: "OPENCODE_API_KEY",
        base_env: None,
        default_model: None,
    },
    Known {
        id: "deepseek",
        name: "DeepSeek",
        api: ApiType::Chat,
        base_url: "https://api.deepseek.com",
        env: "DEEPSEEK_API_KEY",
        base_env: None,
        default_model: None,
    },
    Known {
        id: "moonshotai",
        name: "Moonshot AI",
        api: ApiType::Chat,
        base_url: "https://api.moonshot.ai/v1",
        env: "MOONSHOT_API_KEY",
        base_env: None,
        default_model: None,
    },
    Known {
        id: "zai",
        name: "Z.ai (coding plan)",
        api: ApiType::Chat,
        base_url: "https://api.z.ai/api/coding/paas/v4",
        env: "ZAI_API_KEY",
        base_env: None,
        default_model: None,
    },
    Known {
        id: "xai",
        name: "xAI",
        api: ApiType::Responses,
        base_url: "https://api.x.ai/v1",
        env: "XAI_API_KEY",
        base_env: None,
        default_model: None,
    },
    Known {
        id: "groq",
        name: "Groq",
        api: ApiType::Chat,
        base_url: "https://api.groq.com/openai/v1",
        env: "GROQ_API_KEY",
        base_env: None,
        default_model: None,
    },
];
