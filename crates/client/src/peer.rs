//! What the agent said of itself when the connection started, which decides what a front end offers: another ACP
//! agent answers none of the `_codezal/*` requests and may lack parts of ACP that Codezal's agent has.

use serde_json::Value;

/// The agent, as its `initialize` answer describes it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Peer {
    /// Its `agentInfo.title`, else its `agentInfo.name`, else "the agent".
    pub title: String,
    /// Whether it is Codezal's agent, which answers the `_codezal/*` requests.
    pub codezal: bool,
    /// Whether it takes a message during a turn (`_session/steering`).
    pub steering: bool,
    /// Whether it opens stored sessions (`session/load`).
    pub load_session: bool,
    /// Whether it lists stored sessions (`session/list`).
    pub list_sessions: bool,
    /// Whether it takes pictures in a message.
    pub images: bool,
    /// How a session's request gives it text to add to its system prompt, if it takes any.
    pub adds_to_prompt: Option<AddsToPrompt>,
    /// How it can be signed in to, as it lists them.
    pub auth_methods: Vec<AuthMethod>,
}

/// Where a session's request carries text for the agent to add to its system prompt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AddsToPrompt {
    /// ACP's `systemPrompt` (`mode: append`), announced in `sessionCapabilities.systemPrompt`.
    Acp,
    /// `_meta.antigravity.systemPrompt.append`, which the Antigravity CLI announces in its capabilities' `_meta`
    /// in place of ACP's field.
    Antigravity,
}

/// One way of signing in that the agent lists.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

impl Peer {
    pub fn from_initialize(v: &Value) -> Peer {
        let caps = &v["agentCapabilities"];
        let info = &v["agentInfo"];
        let title = [&info["title"], &info["name"]]
            .into_iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|t| !t.is_empty())
            .unwrap_or("the agent")
            .to_string();
        // Steering is announced in the capabilities' `_meta` by some agents and in the answer's by others.
        let steering = [caps.get("_meta"), v.get("_meta")]
            .into_iter()
            .flatten()
            .any(|m| m.pointer("/steering/supported").and_then(Value::as_bool) == Some(true));
        let auth_methods = v["authMethods"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = m["id"].as_str()?.to_string();
                let name = m["name"].as_str().unwrap_or(&id).to_string();
                let description = m["description"]
                    .as_str()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .map(str::to_string);
                Some(AuthMethod {
                    id,
                    name,
                    description,
                })
            })
            .collect();
        Peer {
            title,
            codezal: caps.pointer("/_meta/codezal").is_some_and(Value::is_object)
                || info.get("name").and_then(Value::as_str) == Some("codezal"),
            steering,
            load_session: caps.get("loadSession").and_then(Value::as_bool) == Some(true),
            list_sessions: caps
                .pointer("/sessionCapabilities/list")
                .is_some_and(|l| !l.is_null()),
            images: caps
                .pointer("/promptCapabilities/image")
                .and_then(Value::as_bool)
                == Some(true),
            adds_to_prompt: if caps
                .pointer("/sessionCapabilities/systemPrompt")
                .is_some_and(Value::is_object)
            {
                Some(AddsToPrompt::Acp)
            } else if caps
                .pointer("/_meta/antigravity/systemPrompt/append")
                .and_then(Value::as_bool)
                == Some(true)
            {
                Some(AddsToPrompt::Antigravity)
            } else {
                None
            },
            auth_methods,
        }
    }

    /// Whether a request to `method` is one only Codezal's agent answers: its own extensions, and the provider
    /// settings its front ends show.
    pub fn codezal_only(method: &str) -> bool {
        method.starts_with("_codezal/") || method.starts_with("providers/")
    }

    /// What to tell the person when the agent asks to be signed in: the ways it lists, done in the agent's own
    /// program, since a front end does not sign in on another program's behalf.
    pub fn sign_in_hint(&self) -> String {
        let mut text = format!(
            "{} asks to be signed in. Sign in with its own program, then start again.",
            self.title
        );
        for m in &self.auth_methods {
            text.push_str(&format!("\n  {}", m.name));
            if let Some(d) = &m.description {
                text.push_str(&format!(": {d}"));
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codezal_s_agent_is_known_by_its_meta() {
        let p = Peer::from_initialize(&json!({
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": {"image": true},
                "sessionCapabilities": {"list": {}},
                "_meta": {"steering": {"supported": true}, "codezal": {"question": true}}
            },
            "agentInfo": {"name": "codezal", "title": "Codezal"}
        }));
        assert!(p.codezal && p.steering && p.load_session && p.list_sessions && p.images);
        assert_eq!(p.title, "Codezal");
    }

    #[test]
    fn another_agent_is_read_from_its_own_answer() {
        // The shape of a recorded answer from another ACP agent: steering announced outside the capabilities.
        let p = Peer::from_initialize(&json!({
            "agentCapabilities": {"loadSession": true, "promptCapabilities": {"image": false}},
            "agentInfo": {"name": "@example/agent-acp"},
            "authMethods": [
                {"id": "login", "name": "Log in", "description": "Run `example login` in a terminal"},
                {"id": "key"}
            ],
            "_meta": {"steering": {"supported": true}}
        }));
        assert!(!p.codezal && p.steering && p.load_session);
        assert!(!p.list_sessions && !p.images && p.adds_to_prompt.is_none());
        assert_eq!(p.title, "@example/agent-acp");
        let hint = p.sign_in_hint();
        assert!(
            hint.contains("Log in: Run `example login` in a terminal"),
            "{hint}"
        );
        assert!(hint.ends_with("\n  key"), "{hint}");
        assert_eq!(Peer::from_initialize(&json!({})).title, "the agent");
        // Claude Code's adapter announces the system prompt it adds to as an object of the modes it takes.
        let takes = json!({"agentCapabilities": {"sessionCapabilities": {"systemPrompt": {"mode": {"override": {}}}}}});
        assert_eq!(
            Peer::from_initialize(&takes).adds_to_prompt,
            Some(AddsToPrompt::Acp)
        );
        // The Antigravity CLI's answer, as its 1.5.30 gave it.
        let antigravity = json!({"agentCapabilities": {
            "sessionCapabilities": {"load": {}},
            "_meta": {"antigravity": {"tier": true, "systemPrompt": {"append": true}}}
        }});
        assert_eq!(
            Peer::from_initialize(&antigravity).adds_to_prompt,
            Some(AddsToPrompt::Antigravity)
        );
        // Codezal's agent is known by its name too, should a build lack the meta.
        assert!(Peer::from_initialize(&json!({"agentInfo": {"name": "codezal"}})).codezal);
    }

    #[test]
    fn only_codezal_s_requests_are_held_back() {
        assert!(Peer::codezal_only("_codezal/session/rewind"));
        assert!(Peer::codezal_only("providers/list"));
        assert!(!Peer::codezal_only("session/prompt"));
        assert!(!Peer::codezal_only("_session/steering"));
    }
}
