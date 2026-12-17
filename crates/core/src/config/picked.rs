//! Settings a client picks for codezal: whether the model titles new sessions, the advisor's model, a SearXNG
//! instance for web searches, the permission mode new sessions start in, and the most context a conversation lets
//! build up before it is compacted.
//!
//! They are kept in `state.json` under `settings`, beside the model picked last, because `config.json` is the
//! person's own and is never rewritten: its layout would be lost, and so could the order of its providers, the first
//! being the default. A value the config file names wins, and a client shows it as fixed there. Each is read where
//! it is used, so a change reaches the next session, or the next turn, without a restart.

use std::path::Path;
use std::sync::Arc;

use codezal_tools::web_engine::Engine as SearchEngine;
use serde_json::{Map, Value};

use super::{MODE_ASK, MODE_AUTO, MODE_FULL_ACCESS, MODE_PLAN, MODE_SANDBOX};
use crate::Engine;

pub const AUTO_TITLE: &str = "autoTitle";
pub const ADVISOR_MODEL: &str = "advisorModel";
pub const SEARXNG_URL: &str = "searxngUrl";
pub const DEFAULT_MODE: &str = "defaultMode";
pub const CONTEXT_LIMIT: &str = "contextLimit";
/// The smallest context limit a pick may set: below it a conversation would be compacted every few turns.
pub const MIN_CONTEXT_LIMIT: u64 = 20_000;
/// Where in `state.json` the picks are kept.
const SETTINGS: &str = "settings";

/// Which of these settings the config file names (for titles, `CODEZAL_AUTO_TITLE=0` too); those stay as it says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InFile {
    pub auto_title: bool,
    pub advisor_model: bool,
    pub search_engine: bool,
    pub default_mode: bool,
    /// `compaction.limitTokens`.
    pub context_limit: bool,
}

impl InFile {
    /// Whether setting `key` comes from the config file; false for a key that is not one of them.
    pub fn names(&self, key: &str) -> bool {
        match key {
            AUTO_TITLE => self.auto_title,
            ADVISOR_MODEL => self.advisor_model,
            SEARXNG_URL => self.search_engine,
            DEFAULT_MODE => self.default_mode,
            CONTEXT_LIMIT => self.context_limit,
            _ => false,
        }
    }
}

/// The modes a session can start in on this system: the sandbox only where there is one.
pub fn modes() -> Vec<&'static str> {
    let mut modes = vec![MODE_ASK, MODE_AUTO];
    if codezal_exec::Sandbox::available() {
        modes.push(MODE_SANDBOX);
    }
    modes.extend([MODE_PLAN, MODE_FULL_ACCESS]);
    modes
}

fn read(home: &Path) -> Map<String, Value> {
    std::fs::read_to_string(home.join("state.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get(SETTINGS)?.as_object().cloned())
        .unwrap_or_default()
}

/// The text a setting holds, trimmed; none when it is empty or not text.
fn text(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// `value` as it is kept for `key`, or why it cannot be; `None` forgets the pick, as null and empty text do.
fn checked(key: &str, value: Value) -> Result<Option<Value>, String> {
    let value = match value {
        Value::Null => return Ok(None),
        Value::String(t) if t.trim().is_empty() => return Ok(None),
        Value::String(t) => Value::String(t.trim().to_string()),
        other => other,
    };
    match (key, &value) {
        (AUTO_TITLE, Value::Bool(_)) | (ADVISOR_MODEL, Value::String(_)) => Ok(Some(value)),
        (SEARXNG_URL, Value::String(url)) => SearchEngine::searxng(url).map(|_| Some(value)),
        (DEFAULT_MODE, Value::String(mode)) if modes().contains(&mode.as_str()) => Ok(Some(value)),
        (DEFAULT_MODE, _) => Err(format!(
            "unknown mode {value}; use {}",
            modes().join(", ")
        )),
        (CONTEXT_LIMIT, Value::Number(n)) if n.as_u64().is_some_and(|n| n >= MIN_CONTEXT_LIMIT) => {
            Ok(Some(value))
        }
        (CONTEXT_LIMIT, _) => Err(format!(
            "`{key}` takes a number of tokens, at least {MIN_CONTEXT_LIMIT}, or null for the model's window"
        )),
        (AUTO_TITLE | ADVISOR_MODEL | SEARXNG_URL, _) => {
            Err(format!("`{key}` does not take {value}"))
        }
        _ => Err(format!(
            "unknown setting `{key}`; use {AUTO_TITLE}, {ADVISOR_MODEL}, {SEARXNG_URL}, {DEFAULT_MODE} or {CONTEXT_LIMIT}"
        )),
    }
}

/// Picks `value` for setting `key`, keeping the other picks and the rest of `state.json`.
pub fn save(home: &Path, key: &str, value: Value) -> Result<(), String> {
    let value = checked(key, value)?;
    super::update_state(home, |state| {
        let mut picks = state
            .get(SETTINGS)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        match value {
            Some(v) => picks.insert(key.to_string(), v),
            None => picks.remove(key),
        };
        if picks.is_empty() {
            state.remove(SETTINGS);
        } else {
            state.insert(SETTINGS.to_string(), Value::Object(picks));
        }
    })
    .map_err(|e| format!("cannot change state.json: {e}"))
}

impl Engine {
    fn picked(&self) -> Map<String, Value> {
        read(self.home())
    }

    /// Whether the session's model titles a new session after its first answer.
    pub fn auto_title(&self) -> bool {
        if self.config.in_file.auto_title {
            return self.config.auto_title;
        }
        self.picked()
            .get(AUTO_TITLE)
            .and_then(Value::as_bool)
            .unwrap_or(self.config.auto_title)
    }

    /// The model the `advisor` tool asks; none leaves the tool out.
    pub fn advisor_model(&self) -> Option<String> {
        if self.config.in_file.advisor_model {
            return self.config.advisor_model.clone();
        }
        text(&self.picked(), ADVISOR_MODEL)
    }

    /// The engine `web_search` uses in place of the provider's own search; none for the provider's.
    pub fn search_engine(&self) -> Option<Arc<SearchEngine>> {
        if self.config.in_file.search_engine {
            return self.config.search_engine.clone();
        }
        let url = text(&self.picked(), SEARXNG_URL)?;
        SearchEngine::searxng(&url).ok().map(Arc::new)
    }

    /// The permission mode a new session starts in, before its project's settings tighten it.
    pub fn default_mode(&self) -> String {
        if self.config.in_file.default_mode {
            return self.config.default_mode.clone();
        }
        // A pick made where the system had a sandbox is not used where it has none.
        text(&self.picked(), DEFAULT_MODE)
            .filter(|m| modes().contains(&m.as_str()))
            .unwrap_or_else(|| self.config.default_mode.clone())
    }

    /// The most context compaction lets a conversation build up, whatever the window; none leaves it to the window.
    pub fn context_limit(&self) -> Option<u64> {
        if self.config.in_file.context_limit {
            return self.config.compaction.limit_tokens;
        }
        self.picked()
            .get(CONTEXT_LIMIT)
            .and_then(Value::as_u64)
            .filter(|n| *n >= MIN_CONTEXT_LIMIT)
    }

    /// When compaction comes, with the context limit picked here, read at each check so a pick reaches the
    /// conversation going on.
    pub fn compaction(&self) -> super::Compaction {
        super::Compaction {
            limit_tokens: self.context_limit(),
            ..self.config.compaction.clone()
        }
    }

    /// Each setting with whether the config file fixes it, as `_codezal/settings` gives them.
    pub fn picked_settings(&self) -> Value {
        let fixed = self.config.in_file;
        let row = |value: Value, fixed: bool| {
            let mut m = Map::new();
            m.insert("value".into(), value);
            m.insert("fixed".into(), Value::Bool(fixed));
            m
        };
        let url = match self.search_engine().as_deref() {
            Some(SearchEngine::Searxng { url }) => Value::String(url.clone()),
            _ => Value::Null,
        };
        let mut search = row(url, fixed.search_engine);
        if fixed.search_engine {
            let engine = match self.config.search_engine.as_deref() {
                Some(SearchEngine::Brave { .. }) => "brave",
                _ => "searxng",
            };
            search.insert("engine".into(), Value::String(engine.into()));
        }
        let mut mode = row(Value::String(self.default_mode()), fixed.default_mode);
        mode.insert(
            "modes".into(),
            Value::Array(
                modes()
                    .into_iter()
                    .map(|m| Value::String(m.into()))
                    .collect(),
            ),
        );
        let mut out = Map::new();
        out.insert(
            AUTO_TITLE.into(),
            Value::Object(row(Value::Bool(self.auto_title()), fixed.auto_title)),
        );
        out.insert(
            ADVISOR_MODEL.into(),
            Value::Object(row(
                self.advisor_model().map_or(Value::Null, Value::String),
                fixed.advisor_model,
            )),
        );
        out.insert(SEARXNG_URL.into(), Value::Object(search));
        out.insert(DEFAULT_MODE.into(), Value::Object(mode));
        out.insert(
            CONTEXT_LIMIT.into(),
            Value::Object(row(
                self.context_limit().map_or(Value::Null, Value::from),
                fixed.context_limit,
            )),
        );
        Value::Object(out)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::config::{Config, FileConfig};

    fn engine(home: &Path, file: &str) -> Arc<Engine> {
        let file: FileConfig = serde_json::from_str(file).unwrap();
        let config = Config::from_parts(home, file, &|_| None).unwrap();
        Engine::new(config, None).unwrap()
    }

    #[test]
    fn a_pick_is_used_at_once_and_kept_beside_the_rest_of_the_state() {
        let home = tempfile::tempdir().unwrap();
        super::super::save_last_model(home.path(), "p::m").unwrap();
        let e = engine(home.path(), "{}");
        assert!(e.auto_title());
        assert_eq!(e.advisor_model(), None);
        assert_eq!(e.search_engine(), None);
        assert_eq!(e.default_mode(), MODE_FULL_ACCESS);

        save(home.path(), AUTO_TITLE, json!(false)).unwrap();
        save(home.path(), ADVISOR_MODEL, json!("  p::big ")).unwrap();
        save(
            home.path(),
            SEARXNG_URL,
            json!("http://localhost:8888/search"),
        )
        .unwrap();
        save(home.path(), DEFAULT_MODE, json!(MODE_ASK)).unwrap();
        assert_eq!(e.compaction().threshold(1_000_000), 850_000);
        save(home.path(), CONTEXT_LIMIT, json!(200_000)).unwrap();
        assert_eq!(e.context_limit(), Some(200_000));
        assert_eq!(e.compaction().threshold(1_000_000), 200_000);
        assert_eq!(e.picked_settings()[CONTEXT_LIMIT]["value"], 200_000);
        assert!(save(home.path(), CONTEXT_LIMIT, json!(5_000)).is_err());
        assert!(save(home.path(), CONTEXT_LIMIT, json!("200k")).is_err());
        assert!(!e.auto_title());
        assert_eq!(e.advisor_model().as_deref(), Some("p::big"));
        assert_eq!(
            e.search_engine().as_deref(),
            Some(&SearchEngine::Searxng {
                url: "http://localhost:8888".into()
            })
        );
        assert_eq!(e.default_mode(), MODE_ASK);
        assert_eq!(
            super::super::Stored::load(home.path())
                .last_model
                .as_deref(),
            Some("p::m")
        );

        // Null and empty text forget a pick; the others stay.
        save(home.path(), ADVISOR_MODEL, Value::Null).unwrap();
        save(home.path(), SEARXNG_URL, json!(" ")).unwrap();
        save(home.path(), CONTEXT_LIMIT, Value::Null).unwrap();
        assert_eq!(e.context_limit(), None);
        assert_eq!(e.advisor_model(), None);
        assert_eq!(e.search_engine(), None);
        assert_eq!(e.default_mode(), MODE_ASK);
    }

    #[test]
    fn what_the_config_file_names_wins_over_a_pick() {
        let home = tempfile::tempdir().unwrap();
        save(home.path(), AUTO_TITLE, json!(true)).unwrap();
        save(home.path(), ADVISOR_MODEL, json!("p::picked")).unwrap();
        save(home.path(), SEARXNG_URL, json!("http://localhost:1")).unwrap();
        save(home.path(), DEFAULT_MODE, json!(MODE_PLAN)).unwrap();
        save(home.path(), CONTEXT_LIMIT, json!(100_000)).unwrap();
        let e = engine(
            home.path(),
            r#"{"autoTitle": false, "advisorModel": "p::file", "defaultMode": "ask",
                "compaction": {"limitTokens": 300000},
                "searchEngine": {"engine": "brave", "apiKeyEnv": "NO_SUCH_KEY"}}"#,
        );
        assert!(!e.auto_title());
        assert_eq!(e.advisor_model().as_deref(), Some("p::file"));
        assert_eq!(e.default_mode(), MODE_ASK);
        assert!(matches!(
            e.search_engine().as_deref(),
            Some(SearchEngine::Brave { .. })
        ));
        let shown = e.picked_settings();
        assert_eq!(e.context_limit(), Some(300_000));
        for key in [
            AUTO_TITLE,
            ADVISOR_MODEL,
            SEARXNG_URL,
            DEFAULT_MODE,
            CONTEXT_LIMIT,
        ] {
            assert_eq!(shown[key]["fixed"], true, "{key}");
        }
        assert_eq!(shown[SEARXNG_URL]["engine"], "brave");
        assert_eq!(shown[SEARXNG_URL]["value"], Value::Null);
    }

    #[test]
    fn a_title_turned_off_in_the_environment_is_fixed() {
        let home = tempfile::tempdir().unwrap();
        save(home.path(), AUTO_TITLE, json!(true)).unwrap();
        let config = Config::from_parts(home.path(), FileConfig::default(), &|k| {
            (k == "CODEZAL_AUTO_TITLE").then(|| "0".to_string())
        })
        .unwrap();
        let e = Engine::new(config, None).unwrap();
        assert!(!e.auto_title());
        assert_eq!(e.picked_settings()[AUTO_TITLE]["fixed"], true);
    }

    #[test]
    fn a_value_that_cannot_be_used_is_refused_and_nothing_changes() {
        let home = tempfile::tempdir().unwrap();
        save(home.path(), DEFAULT_MODE, json!(MODE_ASK)).unwrap();
        for (key, value) in [
            (DEFAULT_MODE, json!("Ask")),
            (DEFAULT_MODE, json!(true)),
            (AUTO_TITLE, json!("no")),
            (ADVISOR_MODEL, json!(3)),
            (SEARXNG_URL, json!("ftp://host")),
            (SEARXNG_URL, json!("not an address")),
            ("model", json!("p::m")),
        ] {
            assert!(
                save(home.path(), key, value.clone()).is_err(),
                "{key} {value}"
            );
        }
        let e = engine(home.path(), "{}");
        assert_eq!(e.default_mode(), MODE_ASK);
        assert_eq!(e.picked_settings()[DEFAULT_MODE]["modes"], json!(modes()));
    }

    #[test]
    fn picks_made_at_once_all_stay() {
        let home = tempfile::tempdir().unwrap();
        std::thread::scope(|s| {
            for i in 0..8 {
                let home = home.path();
                s.spawn(move || {
                    if i % 2 == 0 {
                        save(home, ADVISOR_MODEL, json!(format!("p::m{i}"))).unwrap();
                        save(home, AUTO_TITLE, json!(false)).unwrap();
                    } else {
                        super::super::save_last_model(home, &format!("p::last{i}")).unwrap();
                        save(home, SEARXNG_URL, json!("http://localhost:1")).unwrap();
                    }
                });
            }
        });
        let e = engine(home.path(), "{}");
        assert!(e.advisor_model().is_some());
        assert!(!e.auto_title());
        assert!(e.search_engine().is_some());
        assert!(super::super::Stored::load(home.path()).last_model.is_some());
    }
}
