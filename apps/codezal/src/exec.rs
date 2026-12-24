//! `codezal exec`: one prompt, answer on stdout, progress on stderr; or, with `--json`, every event of the turn as
//! a line of JSON on stdout, for scripts and CI.

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use codezal_client::{AcpClient, Event};
use codezal_protocol::{
    method, ContentBlock, PermissionOutcome, RequestPermissionResponse, SessionUpdate,
    ToolCallContent, ToolCallStatus,
};
use serde_json::{json, Value};

pub struct Options {
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub ask: bool,
    /// Events as JSON Lines on stdout instead of the answer.
    pub json: bool,
    /// Go on with the folder's most recent session.
    pub continue_last: bool,
    /// Go on with this session.
    pub resume: Option<String>,
    /// Where to write the last answer as well.
    pub output_last_message: Option<PathBuf>,
    /// Work in a git worktree of its own.
    pub worktree: bool,
    pub prompt: Vec<String>,
}

pub async fn run(o: Options) -> Result<()> {
    let mut text = o.prompt.join(" ");
    if text.trim().is_empty() || text == "-" {
        if std::io::stdin().is_terminal() {
            bail!("give a prompt: codezal exec \"what to do\" (or pipe it on stdin)");
        }
        text.clear();
        std::io::stdin().read_to_string(&mut text)?;
    }
    if text.trim().is_empty() {
        bail!("the prompt is empty");
    }
    let cwd = match &o.cwd {
        Some(c) => std::fs::canonicalize(c).with_context(|| format!("{}", c.display()))?,
        None => std::env::current_dir()?,
    };
    let made = if o.worktree {
        let made = codezal_worktree::make(&cwd).map_err(|why| anyhow::anyhow!("{why}"))?;
        Some(made)
    } else {
        None
    };
    let cwd = made.as_ref().map_or(cwd, |m| m.dir.clone());
    let exe = std::env::current_exe()?;
    let (client, mut events) = AcpClient::spawn(&exe, &["acp"], None).await?;
    // No one answers the model's questions here; the agent tells the model to decide itself.
    client.initialize(false).await?;
    let out = Out { json: o.json };

    let resume = match (&o.resume, o.continue_last) {
        (Some(id), _) => Some(id.clone()),
        (None, true) => {
            let list = client
                .request(method::SESSION_LIST, json!({ "cwd": cwd }))
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            // An archived session was put away; going on means the newest one still in use.
            let newest = list
                .get("sessions")
                .and_then(Value::as_array)
                .and_then(|s| {
                    s.iter()
                        .find(|s| s.pointer("/_meta/codezal/archived") != Some(&json!(true)))
                })
                .and_then(|s| s.get("sessionId")?.as_str())
                .map(str::to_string);
            match newest {
                Some(id) => Some(id),
                None => bail!("no session in {} to continue", cwd.display()),
            }
        }
        (None, false) => None,
    };
    let sid = match &resume {
        Some(id) => {
            client
                .request(
                    method::SESSION_RESUME,
                    json!({"sessionId": id, "cwd": cwd, "mcpServers": []}),
                )
                .await
                .map_err(|e| anyhow::anyhow!("cannot open session {id}: {}", e.message))?;
            id.clone()
        }
        None => client
            .request(method::SESSION_NEW, json!({"cwd": cwd, "mcpServers": []}))
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message))?
            .get("sessionId")
            .and_then(Value::as_str)
            .context("no session id")?
            .to_string(),
    };
    out.event(json!({"type": "session", "sessionId": sid, "resumed": resume.is_some()}));
    if o.ask {
        client
            .request(
                method::SESSION_SET_MODE,
                json!({"sessionId": sid, "modeId": "ask"}),
            )
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
    }
    if let Some(m) = &o.model {
        client
            .request(
                method::SESSION_SET_CONFIG_OPTION,
                json!({"sessionId": sid, "configId": "model", "value": m}),
            )
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
    }

    let prompt_client = client.clone();
    let prompt_sid = sid.clone();
    let mut turn = tokio::spawn(async move {
        prompt_client
            .request(
                method::SESSION_PROMPT,
                json!({"sessionId": prompt_sid, "prompt": [ContentBlock::text(text)]}),
            )
            .await
    });
    let mut stdout = std::io::stdout();
    let mut ended_with_newline = true;
    // The answer after the last tool call: what a script wants back.
    let mut last = String::new();
    let mut events_open = true;
    let result = loop {
        // Events first: the client queues a turn's updates before its response, so an answer that streams in
        // right before the turn ends is printed rather than lost to a pick of the finished turn.
        tokio::select! {
            biased;
            ev = events.recv(), if events_open => match ev {
                Some(Event::Update(n)) => {
                    let parent = n.update_parent();
                    match n.update {
                        SessionUpdate::AgentMessageChunk { content: ContentBlock::Text { text }, .. } => {
                            last.push_str(&text);
                            if o.json {
                                out.event(json!({"type": "text", "text": text}));
                            } else {
                                print!("{text}");
                                stdout.flush().ok();
                                ended_with_newline = text.ends_with('\n');
                            }
                        }
                        SessionUpdate::AgentThoughtChunk { content: ContentBlock::Text { text }, .. } => {
                            out.event(json!({"type": "thought", "text": text}));
                        }
                        SessionUpdate::ToolCall(t) => {
                            if parent.is_none() {
                                last.clear();
                            }
                            if o.json {
                                out.event(json!({
                                    "type": "tool_call", "id": t.tool_call_id, "title": t.title,
                                    "kind": t.kind, "input": t.raw_input, "parent": parent,
                                }));
                            } else if parent.is_none() {
                                if !ended_with_newline {
                                    println!();
                                    ended_with_newline = true;
                                }
                                eprintln!("▸ {}", t.title);
                            }
                        }
                        SessionUpdate::ToolCallUpdate(u) if matches!(u.status, Some(ToolCallStatus::Completed | ToolCallStatus::Failed)) => {
                            if o.json {
                                let (output, changed) = result_of(u.content.as_deref());
                                out.event(json!({
                                    "type": "tool_result", "id": u.tool_call_id, "status": u.status,
                                    "output": output, "changed": changed, "parent": parent,
                                }));
                            } else if u.status == Some(ToolCallStatus::Failed) && parent.is_none() {
                                eprintln!("  ✗ {} failed", u.tool_call_id);
                            }
                        }
                        SessionUpdate::Plan { entries } => {
                            out.event(json!({"type": "plan", "entries": entries}));
                        }
                        SessionUpdate::UsageUpdate { used, size, cost, .. } => {
                            out.event(json!({"type": "usage", "used": used, "size": size, "cost": cost}));
                        }
                        _ => {}
                    }
                }
                Some(Event::Permission { request, reply }) => {
                    let title = request.tool_call.title.clone().unwrap_or_default();
                    if o.json {
                        out.event(json!({
                            "type": "declined", "id": request.tool_call.tool_call_id, "title": title,
                        }));
                    } else {
                        eprintln!("▸ declined (no one to ask): {title}");
                    }
                    // Declined this once: no one is there to say "never" either.
                    let reject = request
                        .options
                        .iter()
                        .find(|o| o.kind == "reject_once")
                        .map(|o| o.option_id.clone());
                    let outcome = match reject {
                        Some(option_id) => PermissionOutcome::Selected { option_id },
                        None => PermissionOutcome::Cancelled,
                    };
                    let _ = reply.send(RequestPermissionResponse::from(outcome));
                }
                // Not sent to a client that said it runs unattended; dismissed should one come anyway.
                Some(Event::Question { reply, .. }) => drop(reply),
                // Not sent to a client that does not say it wakes; one run is one turn here.
                Some(Event::Wakeup { .. }) => {}
                Some(Event::Closed) => {}
                None => events_open = false,
            },
            _ = tokio::signal::ctrl_c() => {
                if !o.json {
                    eprintln!("\n[cancelling]");
                }
                client.cancel(&sid);
            }
            r = &mut turn => break r?,
        }
    };
    if !ended_with_newline {
        println!();
    }
    client.shutdown().await;
    // A worktree the turn changed nothing in goes; one with work stays, and where is said, for the caller to merge.
    if let Some(made) = &made {
        if codezal_worktree::tidy(&made.dir) {
            out.event(json!({"type": "worktree", "removed": true}));
        } else {
            out.event(json!({
                "type": "worktree", "removed": false, "path": made.root, "branch": made.branch,
                "base": made.base,
            }));
            if !o.json {
                eprintln!(
                    "the work is in {} on branch {}, to merge into {}",
                    made.root.display(),
                    made.branch,
                    made.base
                );
            }
        }
    }
    if let Some(path) = &o.output_last_message {
        std::fs::write(path, &last).with_context(|| format!("writing {}", path.display()))?;
    }
    match result {
        Ok(v) => {
            let stop = v
                .get("stopReason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            out.event(json!({
                "type": "done", "sessionId": sid, "stopReason": stop, "text": last,
                "usage": v.get("usage").cloned().unwrap_or(Value::Null),
            }));
            match stop.as_str() {
                "end_turn" => Ok(()),
                "cancelled" => std::process::exit(130),
                "" => bail!("unexpected response: {v}"),
                other => bail!("the turn stopped: {other}"),
            }
        }
        Err(e) => {
            let message = e
                .data
                .as_ref()
                .and_then(|d| d.get("details"))
                .and_then(|d| d.as_str())
                .unwrap_or(&e.message)
                .to_string();
            out.event(json!({"type": "error", "sessionId": sid, "message": message}));
            bail!("{message}")
        }
    }
}

/// Where events go: as lines of JSON on stdout with `--json`, nowhere otherwise.
struct Out {
    json: bool,
}

impl Out {
    fn event(&self, v: Value) {
        if self.json {
            let mut stdout = std::io::stdout().lock();
            let _ = writeln!(stdout, "{v}");
            let _ = stdout.flush();
        }
    }
}

/// A finished call's text and the files it changed.
fn result_of(content: Option<&[ToolCallContent]>) -> (String, Vec<String>) {
    let mut text = Vec::new();
    let mut changed = Vec::new();
    for c in content.unwrap_or_default() {
        match c {
            ToolCallContent::Content {
                content: ContentBlock::Text { text: t },
            } => text.push(t.clone()),
            ToolCallContent::Diff { path, .. } => changed.push(path.clone()),
            _ => {}
        }
    }
    (text.join("\n"), changed)
}

/// The subagent call an update belongs to, which the agent names in `_meta`.
trait Parent {
    fn update_parent(&self) -> Option<String>;
}

impl Parent for codezal_protocol::SessionNotification {
    fn update_parent(&self) -> Option<String> {
        let meta = match &self.update {
            SessionUpdate::ToolCall(t) => t.meta.as_ref(),
            SessionUpdate::ToolCallUpdate(u) => u.meta.as_ref(),
            _ => None,
        }?;
        meta.pointer("/codezal/parentToolCallId")?
            .as_str()
            .map(str::to_string)
    }
}
