//! What a turn used, whichever way it ends: its own calls and its subagents', those of a turn or a subagent that failed
//! as well. They were paid for all the same, and a client that adds up what its turns used would miss them.

use codezal_protocol::{PromptResponse, RpcError, StopReason, Usage};
use serde_json::json;

use super::Session;

pub(super) fn add(total: &mut Usage, u: &Usage) {
    total.input_tokens += u.input_tokens;
    total.output_tokens += u.output_tokens;
    total.total_tokens = total.input_tokens + total.output_tokens;
    if let Some(r) = u.cached_read_tokens {
        *total.cached_read_tokens.get_or_insert(0) += r;
    }
    if let Some(w) = u.cached_write_tokens {
        *total.cached_write_tokens.get_or_insert(0) += w;
    }
}

/// What a turn used by its answer. One that failed has it in its error's `data.usage`, as the error is all the client
/// gets of it.
pub(crate) fn of(result: &Result<PromptResponse, RpcError>) -> Option<Usage> {
    match result {
        Ok(r) => r.usage.clone(),
        Err(e) => serde_json::from_value(e.data.as_ref()?.get("usage")?.clone()).ok(),
    }
}

impl Session {
    /// Keeps what a subagent's run used for the turn that ends next: the one that waits for it, or for a subagent in
    /// the background the one after it.
    pub(crate) fn used_by_child(&self, result: &Result<PromptResponse, RpcError>) {
        if let (Some(u), Ok(mut all)) = (of(result), self.child_usage.lock()) {
            all.push(u);
        }
    }

    /// A turn's answer with what it and its subagents used.
    pub(super) fn with_usage(
        &self,
        result: Result<StopReason, RpcError>,
        mut used: Usage,
    ) -> Result<PromptResponse, RpcError> {
        if let Ok(mut children) = self.child_usage.lock() {
            children.drain(..).for_each(|u| add(&mut used, &u));
        }
        match result {
            Ok(stop_reason) => Ok(PromptResponse {
                stop_reason,
                usage: Some(used),
                meta: None,
            }),
            Err(mut e) => {
                if used != Usage::default() {
                    let data = e.data.get_or_insert_with(|| json!({}));
                    if let Some(data) = data.as_object_mut() {
                        data.insert("usage".into(), json!(used));
                    }
                }
                Err(e)
            }
        }
    }
}
