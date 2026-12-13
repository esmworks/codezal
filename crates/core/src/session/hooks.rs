//! The hooks a session runs: on a message before its turn, on each call that ran, and once the model ends its turn.

use codezal_protocol::RpcError;
use codezal_providers::Part;
use codezal_tools::{parse_args, ToolOutput};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::Engine;

use super::{Session, ToolCallItem};

impl Session {
    /// Runs the `beforePrompt` hooks on a message from the person: one may refuse it, and what the others write is
    /// added to it. A subagent's task comes from a model and is left alone.
    pub(super) async fn before_prompt(
        &self,
        eng: &Engine,
        parts: &mut Vec<Part>,
        cancel: &CancellationToken,
    ) -> Result<(), RpcError> {
        if self.parent.is_some() {
            return Ok(());
        }
        let hooks = crate::hooks::for_folder(&eng.config, &self.cwd);
        if hooks.before_prompt.is_empty() {
            return Ok(());
        }
        let prompt: Vec<&str> = parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text } => Some(text.as_str()),
                Part::Image { .. } | Part::Document { .. } => None,
            })
            .collect();
        let said = crate::hooks::run(
            &hooks.before_prompt,
            crate::hooks::Event::BeforePrompt,
            None,
            json!({ "prompt": prompt.join("\n") }),
            &self.hook_place(eng),
            cancel,
        )
        .await;
        if let Some(why) = said.blocked {
            return Err(RpcError::invalid_params(format!(
                "A hook refused this prompt: {why}"
            )));
        }
        for text in said.output {
            parts.push(Part::Text {
                text: format!("[Added by a beforePrompt hook]\n{text}"),
            });
        }
        Ok(())
    }

    pub(super) fn hook_place<'a>(&'a self, eng: &'a Engine) -> crate::hooks::Place<'a> {
        crate::hooks::Place {
            cwd: &self.cwd,
            env: &eng.env,
            reaper: eng.reaper.as_deref(),
            session_id: &self.id,
        }
    }

    /// Runs the `afterTurn` hooks once the model has ended its turn with `answer`; what one that exits with status
    /// 2 wrote, which the model is given to go on with.
    pub(super) async fn after_turn(
        &self,
        eng: &Engine,
        answer: &str,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let hooks = crate::hooks::for_folder(&eng.config, &self.cwd);
        if hooks.after_turn.is_empty() {
            return None;
        }
        crate::hooks::run(
            &hooks.after_turn,
            crate::hooks::Event::AfterTurn,
            None,
            json!({ "answer": crate::hooks::clipped(answer, crate::hooks::RESULT_CHARS) }),
            &self.hook_place(eng),
            cancel,
        )
        .await
        .blocked
    }

    /// Runs the `afterTool` hooks on a call that ran; one that exits with status 2 adds what it wrote to the
    /// result, for the model to act on.
    pub(super) async fn after_tool(
        &self,
        eng: &Engine,
        c: &ToolCallItem,
        mut out: ToolOutput,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let hooks = crate::hooks::for_folder(&eng.config, &self.cwd);
        if hooks.after_tool.is_empty() || cancel.is_cancelled() {
            return out;
        }
        let data = json!({
            "tool": c.name,
            "input": parse_args(&c.arguments).unwrap_or(Value::Null),
            // The hook is the person's own program: it gets what came, without the notice meant for the model.
            "output": crate::hooks::clipped(
                &codezal_tools::untrusted::unwrap(&out.text),
                crate::hooks::RESULT_CHARS,
            ),
            "isError": out.is_error,
        });
        let said = crate::hooks::run(
            &hooks.after_tool,
            crate::hooks::Event::AfterTool,
            Some(&c.name),
            data,
            &self.hook_place(eng),
            cancel,
        )
        .await;
        if let Some(why) = said.blocked {
            out.text = format!("{}\n\n[A hook said about this call]\n{why}", out.text);
        }
        out
    }
}
