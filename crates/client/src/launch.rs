//! The program a front end starts as its agent: `codezal acp`, or another ACP agent named in the `agents` object
//! of the user's config file.
//!
//! An entry runs a command, so it is read only from the user's own file, never from a repository's: opening a
//! repository must not start a program it names.

use std::path::PathBuf;

use serde_json::Value;

/// How to start an agent.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Variables set for the agent on top of the front end's own environment.
    pub env: Vec<(String, String)>,
    /// The entry's name in `agents`; `None` for Codezal's own agent.
    pub name: Option<String>,
}

impl Launch {
    /// `codezal acp`, from this codezal's executable.
    pub fn codezal(exe: PathBuf) -> Self {
        Launch {
            program: exe,
            args: vec!["acp".into()],
            env: Vec::new(),
            name: None,
        }
    }

    /// Whether this is Codezal's own agent, which answers the `_codezal/*` requests.
    pub fn is_codezal(&self) -> bool {
        self.name.is_none()
    }

    /// The agent `name`: the entry of that name in the config file's `agents` (`Null` when the file has none),
    /// else the subscription of that name.
    pub fn named(agents: &Value, name: &str) -> Result<Launch, String> {
        match crate::Subscription::named(name) {
            Some(s) if agents.get(name).is_none() => s.launch(agents),
            _ => Launch::from_config(agents, name),
        }
    }

    /// The entry `name` of the config file's `agents` object (`Null` when the file has none).
    pub fn from_config(agents: &Value, name: &str) -> Result<Launch, String> {
        let entry = agents.get(name).ok_or_else(|| {
            let known = names(agents);
            if known.is_empty() {
                format!("no agent `{name}`: the config file has no `agents` entries")
            } else {
                format!(
                    "no agent `{name}`; the config file names {}",
                    known.join(", ")
                )
            }
        })?;
        let bad = |what: &str| format!("agents.{name}: {what}");
        let entry = entry.as_object().ok_or_else(|| bad("not an object"))?;
        // A misspelt `env` or `args` would otherwise start the agent without them, unnoticed.
        if let Some(other) = entry
            .keys()
            .find(|k| !matches!(k.as_str(), "command" | "args" | "env"))
        {
            return Err(bad(&format!(
                "unknown field `{other}`; use command, args and env"
            )));
        }
        let program = entry
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| bad("`command` is missing or not a string"))?;
        let args = match entry.get("args") {
            None => Vec::new(),
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| bad("`args` holds something other than strings"))?,
            Some(_) => return Err(bad("`args` is not a list")),
        };
        let env = match entry.get("env") {
            None => Vec::new(),
            Some(Value::Object(o)) => o
                .iter()
                .map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| bad("`env` holds something other than strings"))?,
            Some(_) => return Err(bad("`env` is not an object")),
        };
        Ok(Launch {
            program: PathBuf::from(program),
            args,
            env,
            name: Some(name.to_string()),
        })
    }

    /// The command as it would be typed, for messages.
    pub fn command_line(&self) -> String {
        std::iter::once(self.program.display().to_string())
            .chain(self.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The names of the config file's agents, sorted.
pub fn names(agents: &Value) -> Vec<String> {
    agents
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_subscription_is_an_agent_by_its_name_too() {
        assert_eq!(
            Launch::named(&Value::Null, "chatgpt")
                .unwrap()
                .command_line(),
            "codex-acp"
        );
        let agents = json!({"chatgpt": {"command": "my-codex-acp"}});
        assert_eq!(
            Launch::named(&agents, "chatgpt").unwrap().command_line(),
            "my-codex-acp"
        );
        assert!(Launch::named(&Value::Null, "nobody").is_err());
    }

    #[test]
    fn an_entry_gives_its_command_arguments_and_variables() {
        let agents = json!({"claude": {
            "command": "claude-agent-acp",
            "args": ["--verbose"],
            "env": {"CLAUDE_AGENT_ACP_PROTOCOL": "v1"}
        }});
        let l = Launch::from_config(&agents, "claude").unwrap();
        assert_eq!(l.program, PathBuf::from("claude-agent-acp"));
        assert_eq!(l.args, ["--verbose"]);
        assert_eq!(
            l.env,
            [("CLAUDE_AGENT_ACP_PROTOCOL".to_string(), "v1".to_string())]
        );
        assert_eq!(l.name.as_deref(), Some("claude"));
        assert!(!l.is_codezal());
        assert_eq!(l.command_line(), "claude-agent-acp --verbose");
        assert!(Launch::codezal(PathBuf::from("/bin/codezal")).is_codezal());
    }

    #[test]
    fn a_missing_or_malformed_entry_says_what_is_wrong() {
        let none = Launch::from_config(&Value::Null, "claude").unwrap_err();
        assert!(none.contains("no `agents` entries"), "{none}");
        let agents = json!({
            "a": {"command": "x"},
            "typo": {"command": "x", "evn": {}},
            "empty": {"command": " "},
            "args": {"command": "x", "args": "--y"},
            "env": {"command": "x", "env": {"K": 1}}
        });
        let other = Launch::from_config(&agents, "b").unwrap_err();
        assert!(other.contains("names a, args, empty, env, typo"), "{other}");
        assert!(Launch::from_config(&agents, "typo")
            .unwrap_err()
            .contains("unknown field `evn`"));
        assert!(Launch::from_config(&agents, "empty")
            .unwrap_err()
            .contains("`command`"));
        assert!(Launch::from_config(&agents, "args")
            .unwrap_err()
            .contains("not a list"));
        assert!(Launch::from_config(&agents, "env")
            .unwrap_err()
            .contains("other than strings"));
    }
}
