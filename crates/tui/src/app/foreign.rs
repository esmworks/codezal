//! Driving another ACP agent (`codezal --agent <name>`): the TUI offers only what that agent said it has, and
//! says so when a command needs Codezal's own agent instead of failing on a request the agent does not know.

use super::*;
use codezal_client::Peer;

/// How long another agent has to answer `initialize`: it may fetch itself or sign in on its first start.
const FOREIGN_START: Duration = Duration::from_secs(120);

/// Starts `agent`, its stderr going to `log`, and opens the connection. Another agent that does not answer in
/// time, or not as an ACP agent of this version, is stopped with the command and the log named: one that never
/// answers would leave the terminal waiting with nothing on screen. Another agent's sessions get Codezal's memory
/// from `own`, Codezal's own agent's program.
pub(super) async fn start(
    agent: &codezal_client::Launch,
    own: &codezal_client::Launch,
    log: &std::path::Path,
) -> Result<(Arc<AcpClient>, mpsc::UnboundedReceiver<Event>)> {
    let (client, events) = AcpClient::start(agent, Some(log)).await?;
    if agent.is_codezal() {
        client
            .initialize(true)
            .await
            .map_err(|e| anyhow::anyhow!("the agent did not start: {e}"))?;
        return Ok((client, events));
    }
    let failed = match tokio::time::timeout(FOREIGN_START, client.initialize(true)).await {
        Ok(Ok(_)) => None,
        Ok(Err(e)) => Some(e.to_string()),
        Err(_) => Some(format!("no answer within {} s", FOREIGN_START.as_secs())),
    };
    if let Some(why) = failed {
        client.shutdown().await;
        anyhow::bail!(
            "`{}` did not start as an ACP agent ({why}); its output is in {}",
            agent.command_line(),
            log.display()
        );
    }
    client.share_memory(own.program.clone());
    Ok((client, events))
}

/// The TUI's commands that only Codezal's agent answers, without their `/`.
const CODEZAL_ONLY: &[&str] = &[
    "login",
    "agents",
    "jobs",
    "rewind",
    "redo",
    "branch",
    "branches",
    "rename",
    "context-limit",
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

use codezal_client::AUTH_REQUIRED;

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
        assert!(h.contains(&"rewind") && h.contains(&"login"));
        // `/providers` stays: it is the way to another agent, and back to Codezal.
        assert!(!h.contains(&"providers"));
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
