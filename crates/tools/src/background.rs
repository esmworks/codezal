//! Reading and stopping the commands `bash` started in the background (`run_in_background`).

use std::time::Duration;

use codezal_protocol::acp::ToolKind;
use codezal_providers::ToolSpec;
use serde_json::{json, Value};

use crate::{Tool, ToolContext, ToolOutput};

/// The longest a read waits.
const MAX_WAIT_SECS: f64 = 600.0;
/// How long a read waits for `until` when no wait is given.
const UNTIL_WAIT_SECS: f64 = 30.0;

fn id_arg(args: &Value) -> Option<&str> {
    args.get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub struct BashOutputTool;

#[async_trait::async_trait]
impl Tool for BashOutputTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "bash_output".into(),
            description: format!(
                "Read the output a background command (bash with run_in_background) wrote since you last read \
                 it, and whether it still runs. With wait, first wait up to that many seconds for it to end; with \
                 until, return as soon as that text appears in its new output (for example a server's \"ready\" \
                 line), waiting up to wait seconds ({UNTIL_WAIT_SECS} when not given). At most {MAX_WAIT_SECS} \
                 seconds. Long output is cut to its last {}KB; the whole is in the file the command writes to.",
                crate::builtin::MAX_BYTES / 1024
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "The command's id, such as bg1"},
                    "wait": {"type": "number", "description": "Seconds to wait for it to end, or for `until` (optional)"},
                    "until": {"type": "string", "description": "Text to wait for in its output (optional)"}
                },
                "required": ["id"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Other
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        let id = id_arg(args).unwrap_or("?");
        match args.get("until").and_then(Value::as_str) {
            Some(u) => format!("Output of {id} until \"{u}\""),
            None => format!("Output of {id}"),
        }
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(id) = id_arg(&args) else {
            return ToolOutput::error("missing `id`");
        };
        let until = args
            .get("until")
            .and_then(Value::as_str)
            .filter(|u| !u.is_empty());
        let wait = args
            .get("wait")
            .and_then(Value::as_f64)
            .filter(|w| *w > 0.0)
            .unwrap_or(if until.is_some() {
                UNTIL_WAIT_SECS
            } else {
                0.0
            })
            .min(MAX_WAIT_SECS);
        let read = ctx
            .jobs
            .read(
                id,
                Duration::from_secs_f64(wait),
                until,
                crate::builtin::MAX_BYTES,
                &ctx.cancel,
            )
            .await;
        match read {
            Err(e) => ToolOutput::error(e),
            Ok(r) => {
                let mut text = String::new();
                if r.skipped > 0 {
                    text.push_str(&format!(
                        "[{} earlier bytes left out; the whole output is in {}]\n",
                        r.skipped,
                        r.path.display()
                    ));
                }
                if r.output.is_empty() {
                    text.push_str("(no new output)\n");
                } else {
                    text.push_str(&r.output);
                    if !text.ends_with('\n') {
                        text.push('\n');
                    }
                }
                match (&r.found, &r.ended) {
                    (Some(false), None) => text.push_str(&format!(
                        "[\"{}\" did not appear in {wait} s]\n",
                        until.unwrap_or_default()
                    )),
                    (Some(false), Some(_)) => text.push_str(&format!(
                        "[\"{}\" did not appear]\n",
                        until.unwrap_or_default()
                    )),
                    _ => {}
                }
                match &r.ended {
                    Some(e) => text.push_str(&format!("[{id} {e}]")),
                    None => text.push_str(&format!("[{id} is still running]")),
                }
                ToolOutput::ok(text)
            }
        }
    }
}

pub struct BashKillTool;

#[async_trait::async_trait]
impl Tool for BashKillTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "bash_kill".into(),
            description:
                "Stop a background command (bash with run_in_background) and everything it started."
                    .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "The command's id, such as bg1"}
                },
                "required": ["id"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Other
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        format!("Stop {}", id_arg(args).unwrap_or("?"))
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(id) = id_arg(&args) else {
            return ToolOutput::error("missing `id`");
        };
        match ctx.jobs.stop(id).await {
            Ok(e) => ToolOutput::ok(format!("{id} {e}")),
            Err(e) => ToolOutput::error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::BashTool;
    use tokio_util::sync::CancellationToken;

    fn ctx(dir: &std::path::Path) -> ToolContext {
        ToolContext {
            sandbox: None,
            search: Default::default(),
            cwd: dir.into(),
            cancel: CancellationToken::new(),
            reaper: None,
            env: codezal_exec::scrubbed_env(),
            image_input: false,
            pdf_input: false,
            jobs: Default::default(),
            model: None,
        }
    }

    #[tokio::test]
    async fn a_background_command_is_started_read_and_stopped_by_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        let out = BashTool
            .run(
                json!({"command": "echo ready; sleep 30", "run_in_background": true}),
                &ctx,
            )
            .await;
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text.starts_with("Started in the background as bg1."),
            "{}",
            out.text
        );

        let out = BashOutputTool
            .run(json!({"id": "bg1", "until": "ready"}), &ctx)
            .await;
        assert_eq!(out.text, "ready\n[bg1 is still running]");

        let out = BashOutputTool.run(json!({"id": "bg1"}), &ctx).await;
        assert_eq!(out.text, "(no new output)\n[bg1 is still running]");

        let out = BashKillTool.run(json!({"id": "bg1"}), &ctx).await;
        assert_eq!(out.text, "bg1 was stopped");

        let out = BashOutputTool.run(json!({"id": "bg9"}), &ctx).await;
        assert!(out.is_error);
    }

    #[tokio::test]
    async fn waiting_returns_when_the_command_ends() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        BashTool
            .run(
                json!({"command": "sleep 0.2; echo done; exit 2", "run_in_background": true}),
                &ctx,
            )
            .await;
        let out = BashOutputTool
            .run(json!({"id": "bg1", "wait": 20}), &ctx)
            .await;
        assert_eq!(out.text, "done\n[bg1 exited with code 2]");
    }
}
