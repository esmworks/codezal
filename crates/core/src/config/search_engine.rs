//! The `searchEngine` part of the config file: a search engine `web_search` uses in place of the provider's own
//! search ([`codezal_tools::websearch::route`]). Only the person's own config names one, or a SearXNG address they
//! pick in a client ([`super::picked`]): a repository's settings could otherwise send every search, and what it
//! asks, to a server of its own.

use std::sync::Arc;

use codezal_tools::web_engine::Engine;
use serde::Deserialize;
use serde_json::Value;

use super::key_command;

/// Where a Brave key is looked for when the config does not say: the name Brave's own documents use, then a
/// shorter one people also use.
const BRAVE_KEY_ENVS: [&str; 2] = ["BRAVE_SEARCH_API_KEY", "BRAVE_API_KEY"];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileSearchEngine {
    engine: String,
    url: Option<String>,
    api_key_env: Option<String>,
    api_key_command: Option<String>,
}

/// Reads the `searchEngine` value of the config file. What cannot be used is left out with a note in `problems`,
/// so a mistake there never stops codezal from starting; a Brave engine without a key stays, so that a search
/// says what is missing instead of quietly going to the provider.
pub(super) fn read(
    value: Option<Value>,
    env: &dyn Fn(&str) -> Option<String>,
    problems: &mut Vec<String>,
) -> Option<Arc<Engine>> {
    let file: FileSearchEngine = match serde_json::from_value(value?) {
        Ok(f) => f,
        Err(e) => {
            problems.push(format!(
                "`searchEngine` in the config file was left out ({e})"
            ));
            return None;
        }
    };
    let engine = match file.engine.as_str() {
        "searxng" => {
            let Some(url) = file.url.as_deref() else {
                problems.push(
                    "`searchEngine` was left out: SearXNG needs the instance's `url`".to_string(),
                );
                return None;
            };
            match Engine::searxng(url) {
                Ok(engine) => engine,
                Err(why) => {
                    problems.push(format!("`searchEngine` was left out: {why}"));
                    return None;
                }
            }
        }
        "brave" => Engine::brave(brave_key(&file, env, problems)),
        other => {
            problems.push(format!(
                "`searchEngine` was left out: `engine` `{other}` is not one of searxng, brave"
            ));
            return None;
        }
    };
    Some(Arc::new(engine))
}

/// The key from `apiKeyCommand`, else from `apiKeyEnv`, else from Brave's usual variables. The first line, when a
/// command prints several.
fn brave_key(
    file: &FileSearchEngine,
    env: &dyn Fn(&str) -> Option<String>,
    problems: &mut Vec<String>,
) -> Option<String> {
    if let Some(command) = &file.api_key_command {
        match key_command::key(command) {
            Ok(text) => {
                if let Some(key) = text.lines().map(str::trim).find(|l| !l.is_empty()) {
                    return Some(key.to_string());
                }
            }
            Err(why) => problems.push(format!(
                "`searchEngine`: `apiKeyCommand` gave no key, {why}"
            )),
        }
    }
    let found = match &file.api_key_env {
        Some(name) => env(name),
        None => BRAVE_KEY_ENVS.iter().find_map(|name| env(name)),
    };
    if found.is_none() {
        let looked = match &file.api_key_env {
            Some(name) => name.clone(),
            None => BRAVE_KEY_ENVS.join(" or "),
        };
        problems.push(format!(
            "`searchEngine`: Brave Search has no key; set {looked}, or `apiKeyCommand`"
        ));
    }
    found
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    fn engine(value: Value, env: &dyn Fn(&str) -> Option<String>) -> (Option<Engine>, Vec<String>) {
        let mut problems = Vec::new();
        let e = read(Some(value), env, &mut problems).map(|e| (*e).clone());
        (e, problems)
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn unset_is_none_and_quiet() {
        let mut problems = Vec::new();
        assert!(read(None, &no_env, &mut problems).is_none());
        assert!(problems.is_empty());
    }

    #[test]
    fn searxng_needs_a_web_address() {
        let (e, p) = engine(
            json!({"engine": "searxng", "url": "http://localhost:8888/"}),
            &no_env,
        );
        assert_eq!(
            e,
            Some(Engine::Searxng {
                url: "http://localhost:8888".into()
            })
        );
        assert!(p.is_empty(), "{p:?}");
        for value in [
            json!({"engine": "searxng"}),
            json!({"engine": "searxng", "url": "ftp://h"}),
            json!({"engine": "duckduckgo"}),
            json!({"engine": "searxng", "url": "http://h", "extra": 1}),
            json!("searxng"),
        ] {
            let (e, p) = engine(value.clone(), &no_env);
            assert!(e.is_none(), "{value}");
            assert_eq!(p.len(), 1, "{value}: {p:?}");
        }
    }

    fn brave_key(value: Value) -> (Option<String>, Vec<String>) {
        let env = |k: &str| match k {
            "BRAVE_API_KEY" => Some("from-short".to_string()),
            "MINE" => Some("from-mine".to_string()),
            _ => None,
        };
        match engine(value, &env) {
            (Some(Engine::Brave { key, .. }), p) => (key, p),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn brave_takes_its_key_from_a_named_variable_or_its_own() {
        assert_eq!(
            brave_key(json!({"engine": "brave"})).0.as_deref(),
            Some("from-short")
        );
        assert_eq!(
            brave_key(json!({"engine": "brave", "apiKeyEnv": "MINE"}))
                .0
                .as_deref(),
            Some("from-mine")
        );
        // No key anywhere: Brave stays, so a search says what is missing, and the config says it too.
        let (k, p) = brave_key(json!({"engine": "brave", "apiKeyEnv": "NONE"}));
        assert!(k.is_none());
        assert!(p.iter().any(|p| p.contains("NONE")), "{p:?}");
    }

    // The commands are written for `sh`.
    #[cfg(unix)]
    #[test]
    fn brave_takes_the_first_key_a_command_prints_else_a_variable() {
        assert_eq!(
            brave_key(json!({"engine": "brave", "apiKeyCommand": "printf 'k-1\\nk-2\\n'"}))
                .0
                .as_deref(),
            Some("k-1")
        );
        let (k, p) = brave_key(json!({"engine": "brave", "apiKeyCommand": "exit 3"}));
        assert_eq!(k.as_deref(), Some("from-short"));
        assert!(p.iter().any(|p| p.contains("apiKeyCommand")), "{p:?}");
    }
}
