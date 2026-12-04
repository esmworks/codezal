//! The environment handed to shell commands: the agent's own environment minus anything that looks like a
//! credential, so a command the model writes cannot read a provider key or a token by printing `env`.

const SECRET_MARKERS: &[&str] = &[
    "API_KEY",
    "APIKEY",
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "CREDENTIAL",
    "PRIVATE_KEY",
    "ACCESS_KEY",
    "_AUTH",
    "SESSION_KEY",
    "COOKIE",
];

const SECRET_PREFIXES: &[&str] = &[
    "AWS_",
    "ANTHROPIC_",
    "OPENAI_",
    "OPENROUTER_",
    "AZURE_OPENAI",
    "GEMINI_",
    "GOOGLE_API",
    "DEEPSEEK_",
    "GROQ_",
    "XAI_",
    "MISTRAL_",
    "COHERE_",
    "TOGETHER_",
    "FIREWORKS_",
    "HF_",
    "HUGGING",
    "CODEZAL_",
];

/// Names that match a marker but are needed for ordinary work (git over SSH, X11) and hold no secret themselves.
const KEEP: &[&str] = &["SSH_AUTH_SOCK", "XAUTHORITY"];

/// Whether a variable of this name is withheld from commands.
pub fn is_secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if KEEP.contains(&upper.as_str()) {
        return false;
    }
    SECRET_MARKERS.iter().any(|m| upper.contains(m))
        || SECRET_PREFIXES.iter().any(|p| upper.starts_with(p))
}

/// The current environment without credential-like variables.
pub fn scrubbed_env() -> Vec<(String, String)> {
    std::env::vars()
        .filter(|(k, _)| !is_secret_name(k))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withholds_credentials_and_keeps_the_rest() {
        for name in [
            "OPENAI_API_KEY",
            "GITHUB_TOKEN",
            "my_password",
            "AWS_REGION",
            "ANTHROPIC_BASE_URL",
            "CODEZAL_HOME",
            "NPM_CONFIG__AUTH",
        ] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in [
            "PATH",
            "HOME",
            "LANG",
            "TERM",
            "USER",
            "SHELL",
            "TMPDIR",
            "SSH_AUTH_SOCK",
        ] {
            assert!(!is_secret_name(name), "{name}");
        }
    }
}
