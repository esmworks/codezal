//! Running the tool calls of a response: announcing them, preparing each (its arguments, the permission question,
//! hooks), running the ones that only read alongside each other, and reporting what each gave.

use std::path::Path;
use std::sync::Arc;

use codezal_protocol::{
    ContentBlock, SessionUpdate, ToolCall, ToolCallContent, ToolCallStatus, ToolCallUpdate,
};
use codezal_providers::Item;
use codezal_tools::{parse_args, Registry, Tool, ToolContext, ToolOutput};
use futures::StreamExt;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::convert::clip;
use crate::{Client, Engine};

use super::{Session, ToolCallItem, CANCELLED_RESULT};

/// How many calls that only read run at once; more wait for one of them to finish.
const MAX_ALONGSIDE: usize = 8;

/// Added to a command's output when the sandbox refused part of it and running it outside was declined.
const SANDBOX_KEPT_NOTE: &str = "\n\n[The sandbox refused part of this command (\"Operation not permitted\" above) \
and the user declined to run it outside the sandbox. The parts the sandbox allowed have already run.]";
/// Put before the output of a command run again outside the sandbox.
const SANDBOX_AGAIN_NOTE: &str = "[The sandbox refused part of this command, so with the user's leave it ran again \
from the start outside the sandbox; what its first run in the sandbox did is not undone. This is the second run's \
output.]\n\n";

/// A call that has been allowed and runs once awaited.
pub(super) struct Ready {
    pub(super) tool: Arc<dyn Tool>,
    pub(super) args: Value,
    pub(super) ctx: ToolContext,
}

/// Runs a call that [`Session::prepare`] allowed, or gives back why it does not run; true when it ran. A turn
/// stopped while the call waited for others to be allowed does not start it.
async fn run_ready(ready: Result<Ready, Box<ToolOutput>>) -> (ToolOutput, bool) {
    match ready {
        Ok(r) if r.ctx.cancel.is_cancelled() => (ToolOutput::error(CANCELLED_RESULT), false),
        Ok(r) => (r.tool.run(r.args, &r.ctx).await, true),
        Err(out) => (*out, false),
    }
}

impl Session {
    pub(super) fn announce_call(
        &self,
        client: &Arc<dyn Client>,
        registry: &Registry,
        call_id: &str,
        name: &str,
        arguments: &str,
    ) {
        let args = parse_args(arguments).unwrap_or_default();
        let tool = registry.get(name);
        self.notify(
            client,
            SessionUpdate::ToolCall(ToolCall {
                tool_call_id: call_id.into(),
                title: tool
                    .as_ref()
                    .map(|t| t.title(&args))
                    .unwrap_or_else(|| name.into()),
                kind: tool.as_ref().map(|t| t.kind()),
                status: Some(ToolCallStatus::Pending),
                content: vec![],
                locations: tool
                    .as_ref()
                    .map(|t| t.locations(&args, &self.cwd))
                    .unwrap_or_default(),
                meta: crate::subagent::call_meta(name, None)
                    .or_else(|| crate::convert::looking_meta(tool.as_deref(), &args)),
                raw_input: Some(args),
                raw_output: None,
            }),
        );
    }

    /// Tells the client that announced calls will not run. They are not in the history, so they need no result.
    pub(super) fn drop_calls(&self, client: &Arc<dyn Client>, calls: &[ToolCallItem], why: &str) {
        for c in calls {
            self.notify(
                client,
                SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                    tool_call_id: c.call_id.clone(),
                    status: Some(ToolCallStatus::Failed),
                    content: Some(vec![ToolCallContent::Content {
                        content: ContentBlock::text(why),
                    }]),
                    ..Default::default()
                }),
            );
        }
    }

    fn finish_call(&self, client: &Arc<dyn Client>, call_id: &str, out: &ToolOutput) {
        let mut content = Vec::new();
        if let Some(d) = &out.diff {
            content.push(ToolCallContent::Diff {
                path: d.path.clone(),
                old_text: d.old_text.clone(),
                new_text: d.new_text.clone(),
            });
        }
        // The notice around text from outside is for the model; a person is shown what came.
        let shown = codezal_tools::untrusted::unwrap(&out.text);
        content.push(ToolCallContent::Content {
            content: ContentBlock::text(clip(&shown)),
        });
        // A picture the call read is shown with it, so the person sees what the model was given.
        content.extend(crate::convert::result_pictures(&out.images));
        self.notify(
            client,
            SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                tool_call_id: call_id.into(),
                status: Some(if out.is_error {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Completed
                }),
                content: Some(content),
                locations: (!out.locations.is_empty()).then(|| out.locations.clone()),
                raw_output: Some(json!({ "output": clip(&shown), "isError": out.is_error })),
                ..Default::default()
            }),
        );
        if let Some(entries) = &out.plan {
            self.notify(
                client,
                SessionUpdate::Plan {
                    entries: entries.clone(),
                },
            );
        }
    }

    /// Runs the calls and returns one result item per call, in order. Calls run one after another, except that
    /// subagent calls next to each other run together: that is how the model asks for independent tasks to be
    /// done at once, and each works in its own session. Calls next to each other that only read, search or fetch
    /// also run together (see [`Session::run_alongside`]).
    pub(super) async fn run_tools(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        calls: &[ToolCallItem],
        cancel: &CancellationToken,
    ) -> Vec<Item> {
        let mut outs: Vec<ToolOutput> = Vec::with_capacity(calls.len());
        let mut rest = calls;
        while !rest.is_empty() {
            let alongside = rest
                .iter()
                .take_while(|c| registry.get(&c.name).is_some_and(|t| t.parallel()))
                .count();
            if alongside > 1 {
                let Some((group, tail)) = rest.split_at_checked(alongside) else {
                    break;
                };
                outs.extend(
                    self.run_alongside(eng, client, registry, group, cancel)
                        .await,
                );
                rest = tail;
                continue;
            }
            let together = rest
                .iter()
                .take_while(|c| c.name == crate::subagent::NAME)
                .count()
                .max(1);
            let Some((group, tail)) = rest.split_at_checked(together) else {
                break;
            };
            // Each subagent can be stopped alone, from before it starts: those beyond the first few wait.
            let stops: Vec<CancellationToken> = group
                .iter()
                .map(|c| {
                    if c.name != crate::subagent::NAME {
                        return cancel.clone();
                    }
                    let t = cancel.child_token();
                    if let Ok(mut all) = self.subagent_stops.lock() {
                        all.insert(c.call_id.clone(), t.clone());
                    }
                    t
                })
                .collect();
            if let ([call], [stop]) = (group, stops.as_slice()) {
                outs.push(self.run_and_finish(eng, client, registry, call, stop).await);
            } else {
                // Made into a list first: a stream that maps with a closure here trips the compiler's check
                // that the turn's future can move between threads.
                let mut runs = Vec::with_capacity(group.len());
                for (c, stop) in group.iter().zip(&stops) {
                    runs.push(self.run_and_finish(eng, client, registry, c, stop));
                }
                let done: Vec<ToolOutput> = futures::stream::iter(runs)
                    .buffered(crate::subagent::MAX_TOGETHER)
                    .collect()
                    .await;
                outs.extend(done);
            }
            if let Ok(mut all) = self.subagent_stops.lock() {
                for c in group {
                    all.remove(&c.call_id);
                }
            }
            rest = tail;
        }
        calls
            .iter()
            .zip(outs)
            .map(|(c, out)| Item::ToolResult {
                call_id: c.call_id.clone(),
                output: out.text,
                is_error: out.is_error,
                images: out.images,
            })
            .collect()
    }

    /// Stops the subagent that `call_id` runs, or keeps it from starting, in the turn or in the background; false
    /// when no such call is running.
    pub fn stop_subagent(&self, call_id: &str) -> bool {
        let stop = self
            .subagent_stops
            .lock()
            .ok()
            .and_then(|all| all.get(call_id).cloned());
        stop.map(|t| t.cancel()).is_some() || self.background.stop(call_id)
    }

    /// Runs one call and tells the client its result.
    async fn run_and_finish(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        c: &ToolCallItem,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let out = if cancel.is_cancelled() {
            ToolOutput::error(CANCELLED_RESULT)
        } else {
            self.run_one(eng, client, registry, c, cancel).await
        };
        self.finish_call(client, &c.call_id, &out);
        out
    }

    /// Calls that only read run together, so that a model that reads many files at once waits for the slowest
    /// one rather than for their sum. Each is allowed first, one after another and before any of them runs, so
    /// that questions come one at a time as they do for a lone call; then those allowed run, at most
    /// [`MAX_ALONGSIDE`] at once, and each is finished in the order the model gave them.
    async fn run_alongside(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        group: &[ToolCallItem],
        cancel: &CancellationToken,
    ) -> Vec<ToolOutput> {
        let mut runs = Vec::with_capacity(group.len());
        for c in group {
            let ready = if cancel.is_cancelled() {
                Err(Box::new(ToolOutput::error(CANCELLED_RESULT)))
            } else {
                self.prepare(eng, client, registry, c, cancel).await
            };
            runs.push(run_ready(ready));
        }
        let mut done = futures::stream::iter(runs).buffered(MAX_ALONGSIDE);
        let mut outs = Vec::with_capacity(group.len());
        for c in group {
            let out = match done.next().await {
                Some((out, true)) => {
                    let out = self.after_tool(eng, c, out, cancel).await;
                    self.add_nested_instructions(c, out).await
                }
                Some((out, false)) => out,
                None => ToolOutput::error(CANCELLED_RESULT),
            };
            self.finish_call(client, &c.call_id, &out);
            outs.push(out);
        }
        outs
    }

    /// Runs a command in the sandbox; when the sandbox refused part of it, asks whether it may run again outside.
    /// Runs a command in the sandbox; when the sandbox refuses part of it, asks whether it may run again outside.
    async fn run_sandboxed(
        &self,
        client: &Arc<dyn Client>,
        c: &ToolCallItem,
        r: Ready,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let out = r.tool.run(r.args.clone(), &r.ctx).await;
        if !codezal_exec::sandbox_refused(&out.text) || r.ctx.cancel.is_cancelled() {
            return out;
        }
        // Either way the model is told what ran, since the parts the sandbox let through have already run once.
        if !self
            .ask_outside_sandbox(client, r.tool.as_ref(), c, &r.args, cancel)
            .await
        {
            let mut out = out;
            out.text.push_str(SANDBOX_KEPT_NOTE);
            return out;
        }
        let mut ctx = r.ctx;
        ctx.sandbox = None;
        let mut again = r.tool.run(r.args, &ctx).await;
        again.text = format!("{SANDBOX_AGAIN_NOTE}{}", again.text);
        again
    }

    async fn run_one(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        c: &ToolCallItem,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        if c.name == crate::subagent::NAME && registry.get(&c.name).is_some() {
            return self.run_subagent(eng, client, c, cancel).await;
        }
        // Asking needs the client, which a tool does not get; the checks before it (rules, hooks) still apply.
        if c.name == crate::question::NAME && registry.get(&c.name).is_some() {
            let ready = match self.prepare(eng, client, registry, c, cancel).await {
                Ok(r) => r,
                Err(out) => return *out,
            };
            let out = self.run_question(client, c, &ready.args, cancel).await;
            return self.after_tool(eng, c, out, cancel).await;
        }
        // Whether an alarm can wake the model depends on the client, which a tool does not get either.
        if c.name == super::wake::NAME && registry.get(&c.name).is_some() {
            let ready = match self.prepare(eng, client, registry, c, cancel).await {
                Ok(r) => r,
                Err(out) => return *out,
            };
            let out = self.run_schedule_wakeup(client, &ready.args);
            return self.after_tool(eng, c, out, cancel).await;
        }
        // The advisor reads the conversation and asks a model, which a tool cannot reach; the config's rules and
        // the hooks still have their say first.
        if c.name == super::advisor::NAME && registry.get(&c.name).is_some() {
            if let Err(out) = self.prepare(eng, client, registry, c, cancel).await {
                return *out;
            }
            let out = self.run_advisor(eng, client, cancel).await;
            return self.after_tool(eng, c, out, cancel).await;
        }
        // The search reads the session's tools, which a tool cannot reach.
        if c.name == super::on_demand::NAME && registry.get(&c.name).is_some() {
            let ready = match self.prepare(eng, client, registry, c, cancel).await {
                Ok(r) => r,
                Err(out) => return *out,
            };
            let out = self.run_tool_search(&ready.args);
            return self.after_tool(eng, c, out, cancel).await;
        }
        let (out, ran) = match self.prepare(eng, client, registry, c, cancel).await {
            Ok(r) if r.ctx.sandbox.is_some() && !r.ctx.cancel.is_cancelled() => {
                (self.run_sandboxed(client, c, r, cancel).await, true)
            }
            ready => run_ready(ready).await,
        };
        if !ran {
            return out;
        }
        let out = self.after_tool(eng, c, out, cancel).await;
        self.add_nested_instructions(c, out).await
    }

    /// A file read brings the instructions of the folders between it and the working folder that the session
    /// has not seen yet. Done in the order the calls were given, so which read carries them does not depend on
    /// which finished first.
    async fn add_nested_instructions(&self, c: &ToolCallItem, mut out: ToolOutput) -> ToolOutput {
        if c.name == "read" && !out.is_error {
            if let Some(loc) = out.locations.first() {
                let mut st = self.state.lock().await;
                let extra = crate::prompt::nested_instructions(
                    &self.cwd,
                    Path::new(&loc.path),
                    &mut st.nested_instructions,
                );
                out.text.push_str(&extra);
            }
        }
        out
    }
}
