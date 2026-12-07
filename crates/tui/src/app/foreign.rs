//! Driving another ACP agent (`codezal --agent <name>`): the TUI offers only what that agent said it has, and
//! says so when a command needs Codezal's own agent instead of failing on a request the agent does not know.

use super::*;
use codezal_client::Peer;

/// The TUI's commands that only Codezal's agent answers, without their `/`.
const CODEZAL_ONLY: &[&str] = &[
    "providers",
    "login",
    "agents",
    "jobs",
    "rewind",
    "redo",
    "branch",
    "branches",
    "rename",
];

/// The TUI's own commands `peer` cannot carry out, without their `/`: left out of the list and `/help`.
pub(crate) fn hidden(peer: &Peer) -> Vec<&'static str> {
    let mut out = Vec::new();
    if !peer.codezal {
        out.extend_from_slice(CODEZAL_ONLY);
    }
    if !peer.list_sessions {
        out.push("sessions");
    }
    if !peer.load_session {
        out.push("resume");
    }
    out
}

impl App {
    /// Why `cmd` (with its `/`) cannot be done with this agent, if it cannot.
    pub(super) fn not_offered(&self, cmd: &str) -> Option<String> {
        not_offered(&self.peer, &self.commands, cmd)
    }

    /// The text for a failed request; see [`failure_text`].
    pub(super) fn failure_text(&self, e: &RpcError) -> String {
        failure_text(&self.peer, e)
    }

    /// The agent's name for the status line when it is not Codezal's own, whose modes and guards then do not
    /// apply.
    pub fn agent_label(&self) -> Option<&str> {
        (!self.peer.codezal).then_some(self.peer.title.as_str())
    }
}

/// Why `cmd` (with its `/`) cannot be done with `peer`, if it cannot. A command the agent announced under that
/// name (in `announced`) is the agent's own and is never held back.
fn not_offered(peer: &Peer, announced: &[crate::slash::AgentCommand], cmd: &str) -> Option<String> {
    let name = cmd.strip_prefix('/')?;
    let name = if name == "load" { "resume" } else { name };
    if announced.iter().any(|c| c.name == name) || !hidden(peer).contains(&name) {
        return None;
    }
    Some(if CODEZAL_ONLY.contains(&name) {
        format!(
            "/{name} is part of Codezal's own agent; {} does not offer it",
            peer.title
        )
    } else {
        format!("{} does not offer /{name}", peer.title)
    })
}

/// The text for a failed request. Another agent asking to be signed in gets the ways it listed: it is signed in
/// to with its own program, which the TUI does not do for it.
fn failure_text(peer: &Peer, e: &RpcError) -> String {
    if e.code == AUTH_REQUIRED && !peer.codezal {
        return peer.sign_in_hint();
    }
    error_text(e)
}

/// ACP's code for "authentication required".
const AUTH_REQUIRED: i64 = -32000;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn other() -> Peer {
        Peer::from_initialize(&json!({
            "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"list": {}}},
            "agentInfo": {"title": "Other Agent"},
            "authMethods": [{"id": "login", "name": "Log in", "description": "run `other login`"}]
        }))
    }

    #[test]
    fn another_agent_hides_codezal_s_commands_and_what_it_lacks() {
        let h = hidden(&other());
        assert!(h.contains(&"rewind") && h.contains(&"providers"));
        assert!(!h.contains(&"sessions") && !h.contains(&"resume"));
        let bare = Peer::from_initialize(&json!({}));
        assert!(hidden(&bare).contains(&"sessions") && hidden(&bare).contains(&"resume"));
        let codezal = Peer::from_initialize(&json!({
            "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"list": {}}, "_meta": {"codezal": {}}}
        }));
        assert!(hidden(&codezal).is_empty());
    }

    #[test]
    fn a_hidden_command_says_why_and_the_agent_s_own_is_kept() {
        let peer = other();
        assert_eq!(
            not_offered(&peer, &[], "/rewind").unwrap(),
            "/rewind is part of Codezal's own agent; Other Agent does not offer it"
        );
        assert_eq!(not_offered(&peer, &[], "/model"), None);
        assert_eq!(not_offered(&peer, &[], "/help"), None);
        let bare = Peer::from_initialize(&json!({}));
        assert_eq!(
            not_offered(&bare, &[], "/load").unwrap(),
            "the agent does not offer /resume"
        );
        // The agent announcing a command of that name runs its own.
        let own = [crate::slash::AgentCommand::new("agents", "its own")];
        assert_eq!(not_offered(&peer, &own, "/agents"), None);
    }

    #[test]
    fn another_agent_asking_to_sign_in_says_how() {
        let mut peer = other();
        let e = RpcError::new(AUTH_REQUIRED, "Authentication required");
        let text = failure_text(&peer, &e);
        assert!(
            text.starts_with("Other Agent asks to be signed in"),
            "{text}"
        );
        assert!(text.contains("Log in: run `other login`"), "{text}");
        peer.codezal = true;
        assert_eq!(failure_text(&peer, &e), "Authentication required");
    }
}
