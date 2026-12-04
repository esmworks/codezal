//! `codezal exec`: one prompt, answer on stdout, progress on stderr.

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use codezal_client::{AcpClient, Event};
use codezal_protocol::{
    method, ContentBlock, PermissionOutcome, RequestPermissionResponse, SessionUpdate,
    ToolCallStatus,
};
use serde_json::json;

pub async fn run(
    cwd: Option<PathBuf>,
    model: Option<String>,
    ask: bool,
    prompt: Vec<String>,
) -> Result<()> {
    let mut text = prompt.join(" ");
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
    let cwd = match cwd {
        Some(c) => std::fs::canonicalize(&c).with_context(|| format!("{}", c.display()))?,
        None => std::env::current_dir()?,
    };
    let exe = std::env::current_exe()?;
    let (client, mut events) = AcpClient::spawn(&exe, &["acp"], None).await?;
    client.initialize().await?;
    let r = client
        .request(method::SESSION_NEW, json!({"cwd": cwd, "mcpServers": []}))
        .await?;
    let sid = r["sessionId"]
        .as_str()
        .context("no session id")?
        .to_string();
    if ask {
        client
            .request(
                method::SESSION_SET_MODE,
                json!({"sessionId": sid, "modeId": "ask"}),
            )
            .await?;
    }
    if let Some(m) = model {
        client
            .request(
                method::SESSION_SET_CONFIG_OPTION,
                json!({"sessionId": sid, "configId": "model", "value": m}),
            )
            .await?;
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
    let result = loop {
        tokio::select! {
            r = &mut turn => break r?,
            _ = tokio::signal::ctrl_c() => {
                eprintln!("\n[cancelling]");
                client.cancel(&sid);
            }
            ev = events.recv() => match ev {
                Some(Event::Update(n)) => match n.update {
                    SessionUpdate::AgentMessageChunk { content: ContentBlock::Text { text }, .. } => {
                        print!("{text}");
                        stdout.flush().ok();
                        ended_with_newline = text.ends_with('\n');
                    }
                    SessionUpdate::ToolCall(t) => {
                        if !ended_with_newline {
                            println!();
                            ended_with_newline = true;
                        }
                        eprintln!("▸ {}", t.title);
                    }
                    SessionUpdate::ToolCallUpdate(u) if u.status == Some(ToolCallStatus::Failed) => {
                        eprintln!("  ✗ {} failed", u.tool_call_id);
                    }
                    _ => {}
                },
                Some(Event::Permission { request, reply }) => {
                    eprintln!("▸ declined (no one to ask): {}", request.tool_call.title.unwrap_or_default());
                    let reject = request.options.iter().find(|o| o.kind.starts_with("reject")).map(|o| o.option_id.clone());
                    let outcome = match reject {
                        Some(option_id) => PermissionOutcome::Selected { option_id },
                        None => PermissionOutcome::Cancelled,
                    };
                    let _ = reply.send(RequestPermissionResponse { outcome });
                }
                Some(Event::Closed) | None => {}
            }
        }
    };
    if !ended_with_newline {
        println!();
    }
    client.shutdown().await;
    match result {
        Ok(v) => match v["stopReason"].as_str() {
            Some("end_turn") => Ok(()),
            Some("cancelled") => std::process::exit(130),
            Some(other) => bail!("the turn stopped: {other}"),
            None => bail!("unexpected response: {v}"),
        },
        Err(e) => bail!(
            "{}",
            e.data
                .as_ref()
                .and_then(|d| d.get("details"))
                .and_then(|d| d.as_str())
                .unwrap_or(&e.message)
        ),
    }
}
