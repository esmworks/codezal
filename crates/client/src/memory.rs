//! Codezal's memory for another ACP agent: as a session of it opens, the front end asks `codezal memory prompt`
//! for the memory part of the system prompt and gives it in the request's `systemPrompt` (to be added to the
//! agent's own). Every agent a chat runs on then reads and writes the same notes, which Codezal's own agent gets
//! in its prompt already. An agent that does not announce `sessionCapabilities.systemPrompt` gets nothing, since
//! ACP has it refuse a request with a field it cannot apply.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::process::Command;

/// The requests that open a session, which all take its working folder and a `systemPrompt`.
pub(crate) const OPENS_SESSION: &[&str] = &[
    "session/new",
    "session/load",
    "session/resume",
    "session/fork",
];

/// How long `codezal memory prompt` may take: it reads two small files, so longer means something is wrong, and a
/// session opens without the memory rather than waiting on it.
const WAIT: Duration = Duration::from_secs(5);

/// The memory part of the system prompt for `cwd`, from the `codezal` program at `codezal`; `None` when the memory
/// is off or the program does not answer.
pub(crate) async fn section(codezal: &Path, cwd: &str) -> Option<String> {
    let mut cmd = Command::new(codezal);
    cmd.args(["memory", "prompt", "--cwd", cwd])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(crate::CREATE_NO_WINDOW);
    let out = match tokio::time::timeout(WAIT, cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(out)) => {
            tracing::warn!(
                "`{} memory prompt` failed ({}); the session opens without the memory",
                codezal.display(),
                out.status
            );
            return None;
        }
        Ok(Err(e)) => {
            tracing::warn!("cannot run `{} memory prompt`: {e}", codezal.display());
            return None;
        }
        Err(_) => {
            tracing::warn!("`{} memory prompt` gave no answer", codezal.display());
            return None;
        }
    };
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The working folder a session-opening request names, when it asks for no system prompt of its own.
pub(crate) fn wants(method: &str, params: &Value) -> Option<String> {
    if !OPENS_SESSION.contains(&method) || params.get("systemPrompt").is_some() {
        return None;
    }
    params.get("cwd")?.as_str().map(str::to_string)
}

/// Gives the request `text` to add to the agent's system prompt.
pub(crate) fn add(params: &mut Value, text: String) {
    if let Some(fields) = params.as_object_mut() {
        fields.insert(
            "systemPrompt".into(),
            json!({"mode": "append", "content": [{"type": "text", "text": text}]}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_session_opening_without_a_prompt_of_its_own_takes_the_memory() {
        let open = json!({"cwd": "/p", "mcpServers": []});
        assert_eq!(wants("session/load", &open).as_deref(), Some("/p"));
        assert_eq!(wants("session/prompt", &open), None);
        let own = json!({"cwd": "/p", "systemPrompt": {"mode": "override", "content": []}});
        assert_eq!(wants("session/new", &own), None);
        let mut params = open.clone();
        add(&mut params, "# Memory".into());
        assert_eq!(
            params["systemPrompt"],
            json!({"mode": "append", "content": [{"type": "text", "text": "# Memory"}]})
        );
        assert_eq!(params["cwd"], "/p");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_section_is_what_the_program_prints_and_none_when_it_prints_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let write = |name: &str, script: &str| {
            let p = tmp.path().join(name);
            std::fs::write(&p, script).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let says = write("says", "#!/bin/sh\nprintf '\\n# Memory\\nfor %s\\n' \"$4\"\n");
        assert_eq!(
            section(&says, "/p").await.as_deref(),
            Some("# Memory\nfor /p")
        );
        let off = write("off", "#!/bin/sh\n");
        assert_eq!(section(&off, "/p").await, None);
        let fails = write("fails", "#!/bin/sh\necho x\nexit 1\n");
        assert_eq!(section(&fails, "/p").await, None);
        assert_eq!(section(&tmp.path().join("missing"), "/p").await, None);
    }
}
