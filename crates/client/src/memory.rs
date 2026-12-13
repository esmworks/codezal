//! Codezal's memory for another ACP agent: as a session of it opens, the front end asks `codezal memory prompt`
//! for the memory part of the system prompt and gives it in the request, for the agent to add to its own prompt
//! (see [`AddsToPrompt`]). Every agent a chat runs on then reads and writes the same notes, which Codezal's own
//! agent gets in its prompt already. An agent that announces neither way (ACP has it refuse a field it cannot
//! apply) gets the memory as an MCP server instead, `codezal memory mcp`, in the session's `mcpServers`: every ACP
//! agent starts a stdio server, and its tools and their descriptions carry the same notes and rules.
//!
//! A session is given the same text each time it opens through one client, so an agent that compares what a
//! session was opened with (Claude Code's adapter does, and starts a live session anew when it differs) does not
//! restart one only because a note was saved since. It sees the notes as they were when it first opened; Codezal's
//! own agent reads them anew each turn.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use codezal_protocol::method;
use serde_json::{json, Value};
use tokio::process::Command;

use crate::AddsToPrompt;

/// The requests that open a session, which all take its working folder and a `systemPrompt`.
pub(crate) const OPENS_SESSION: &[&str] = &[
    method::SESSION_NEW,
    method::SESSION_LOAD,
    method::SESSION_RESUME,
    method::SESSION_FORK_AT_CURSOR,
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

/// Gives the request `text` to add to the agent's system prompt, the way the agent takes it. Claude Code is also
/// asked, through its adapter's session options, to keep no memory of its own beside it (a variable it reads,
/// set for that session only); another agent passes over a `_meta` key it does not know, as ACP has it.
pub(crate) fn add(params: &mut Value, text: String, way: AddsToPrompt) {
    let Some(fields) = params.as_object_mut() else {
        return;
    };
    let meta = fields.entry("_meta").or_insert_with(|| json!({}));
    if !meta.is_object() {
        *meta = json!({});
    }
    match way {
        AddsToPrompt::Acp => {
            set(
                meta,
                &[
                    "claudeCode",
                    "options",
                    "env",
                    "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
                ],
                json!("1"),
            );
            fields.insert(
                "systemPrompt".into(),
                json!({"mode": "append", "content": [{"type": "text", "text": text}]}),
            );
        }
        AddsToPrompt::Antigravity => set(
            meta,
            &["antigravity", "systemPrompt", "append"],
            json!(text),
        ),
    }
}

/// Lists the memory's MCP server, run by the `codezal` program at `codezal` for `cwd`, among the request's.
pub(crate) fn add_server(params: &mut Value, codezal: &Path, cwd: &str) {
    let Some(fields) = params.as_object_mut() else {
        return;
    };
    let servers = fields.entry("mcpServers").or_insert_with(|| json!([]));
    if !servers.is_array() {
        *servers = json!([]);
    }
    if let Some(list) = servers.as_array_mut() {
        list.retain(|s| s.get("name").and_then(Value::as_str) != Some(SERVER));
        list.push(json!({
            "name": SERVER,
            "command": codezal.display().to_string(),
            "args": ["memory", "mcp", "--cwd", cwd],
            "env": [],
        }));
    }
}

/// The memory's MCP server's name in a session.
const SERVER: &str = "codezal-memory";

/// Puts `value` at `path` in `v`, an object, making the objects on the way and keeping what they hold; what is
/// on the way and not an object is replaced by one.
fn set(v: &mut Value, path: &[&str], value: Value) {
    let Some((last, before)) = path.split_last() else {
        return;
    };
    let mut at = v;
    for key in before {
        let Some(fields) = at.as_object_mut() else {
            return;
        };
        let next = fields.entry(*key).or_insert_with(|| json!({}));
        if !next.is_object() {
            *next = json!({});
        }
        at = next;
    }
    if let Some(fields) = at.as_object_mut() {
        fields.insert((*last).to_string(), value);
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
        let mut params = json!({"cwd": "/p", "_meta": {"claudeCode": {"options": {"model": "m"}}}});
        add(&mut params, "# Memory".into(), AddsToPrompt::Acp);
        assert_eq!(
            params["systemPrompt"],
            json!({"mode": "append", "content": [{"type": "text", "text": "# Memory"}]})
        );
        assert_eq!(
            params["_meta"]["claudeCode"]["options"],
            json!({"model": "m", "env": {"CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1"}})
        );
        assert_eq!(params["cwd"], "/p");
        let mut params = open.clone();
        add(&mut params, "# Memory".into(), AddsToPrompt::Antigravity);
        assert_eq!(
            params["_meta"],
            json!({"antigravity": {"systemPrompt": {"append": "# Memory"}}})
        );
        assert!(params.get("systemPrompt").is_none());
        let mut params = open.clone();
        add_server(&mut params, Path::new("/bin/codezal"), "/p");
        add_server(&mut params, Path::new("/bin/codezal"), "/p");
        assert_eq!(
            params["mcpServers"],
            json!([{"name": "codezal-memory", "command": "/bin/codezal", "args": ["memory", "mcp", "--cwd", "/p"], "env": []}])
        );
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
        let says = write(
            "says",
            "#!/bin/sh\nprintf '\\n# Memory\\nfor %s\\n' \"$4\"\n",
        );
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
