//! Keeping the history within the model's window: when to summarise it, the summary call, and dropping old
//! reasoning a provider will not take back.

use std::sync::Arc;

use codezal_protocol::{ContentBlock, PromptResponse, RpcError, SessionUpdate, StopReason};
use codezal_providers::{
    FinishReason, Item, ModelEvent, ModelRequest, Part, Provider, ProviderError,
};
use futures::StreamExt;
use tokio_util::sync::CancellationToken;

use crate::prices::Tokens;
use crate::{Client, Engine};

use super::{offered, Session, State};

/// The room the summary request's transcript gets at each attempt, in percent of the first: a request refused
/// as too long is sent again a little shorter each time, so that as much detail as fits survives.
const SUMMARY_ROOM_PERCENT: [usize; 4] = [100, 70, 50, 35];
/// Longest summary asked for; notes much longer than this would take back the room compaction freed.
const SUMMARY_MAX_TOKENS: u32 = 16_384;
/// How many times the summary's length limit is widened when a model that reasons first used it up: its
/// reasoning counts against the limit, and some models cannot be told not to reason.
const SUMMARY_WIDEN: u32 = 4;

/// Why a compaction runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Why<'a> {
    /// Checked before every model call; runs only when the context is full enough.
    Full,
    /// The provider refused a request as too long.
    TooLong,
    /// The user asked, with what the summary should concentrate on.
    Asked { focus: Option<&'a str> },
}

/// What a compaction did.
#[derive(Debug, PartialEq)]
pub(crate) enum Compacted {
    /// The history was replaced by a summary; estimated tokens before and after.
    Done {
        before: usize,
        after: usize,
    },
    /// The context is not full enough to compact on its own.
    NotNeeded,
    /// There is no place to cut, for example a history of one message.
    NothingToCut,
    Failed(String),
}

impl Compacted {
    pub(super) fn done(&self) -> bool {
        matches!(self, Compacted::Done { .. })
    }
}

/// About how many tokens the next call starts from: what the last call measured, plus an estimate of what was
/// added after it, which is mostly tool output and can be large. With no measurement (a session just opened or
/// compacted) the whole history is estimated, with `overhead`: the system prompt and tool definitions, which a
/// measurement includes.
pub(super) fn context_estimate(st: &State, overhead: usize) -> u64 {
    let (base, from) = if st.context_tokens == 0 {
        (scaled(overhead, st.scale), 0)
    } else {
        (st.context_tokens, st.context_len.min(st.items.len()))
    };
    let added: usize = st
        .items
        .iter()
        .skip(from)
        .map(crate::compact::estimate)
        .sum();
    base + scaled(added, st.scale)
}

/// The bounds of [`State::scale`]. It only ever corrects upwards: an estimate above what was measured makes a
/// compaction come a little early, never one that frees nothing, and some providers report less than the whole
/// prompt (what they read from their cache left out). Far above, a measurement says more about the request than
/// about the estimate.
const SCALE_BOUNDS: (f64, f64) = (1.0, 8.0);

/// An estimate of `tokens` in measured tokens.
pub(super) fn scaled(tokens: usize, scale: f64) -> u64 {
    (tokens as f64 * scale).round() as u64
}

/// How many tokens the last call measured for each one the estimate gives the request it sent: the system prompt
/// and tools (`overhead`) and the history it covered. `None` with nothing measured since the history was opened
/// or replaced.
pub(super) fn measured_scale(st: &State, overhead: usize) -> Option<f64> {
    if st.context_tokens == 0 {
        return None;
    }
    let estimate = overhead
        + st.items
            .iter()
            .take(st.context_len)
            .map(crate::compact::estimate)
            .sum::<usize>();
    (estimate > 0)
        .then(|| (st.context_tokens as f64 / estimate as f64).clamp(SCALE_BOUNDS.0, SCALE_BOUNDS.1))
}

/// Whether clearing old tool output, leaving about `after` estimated tokens, frees room for as much growth as a
/// compaction keeps (`keep`) under the line, counted in measured tokens.
pub(super) fn clearing_leaves_room(after: usize, scale: f64, keep: u64, threshold: u64) -> bool {
    scaled(after, scale) + keep <= threshold
}

/// Whether the context is full enough to compact on its own. When a compaction left the context near the line,
/// what every request carries besides the history (a long system prompt, many tool definitions) fills most of
/// it, and compacting again at the next step frees almost nothing at the price of a summary each time; so another
/// waits until the history has grown by as much as a compaction keeps, which it can then summarise, or until the
/// longest answer would no longer fit.
pub(super) fn compaction_due(
    st: &State,
    c: &crate::config::Compaction,
    context_window: u64,
    overhead: usize,
) -> bool {
    let estimate = context_estimate(st, overhead);
    let keep = (context_window / 5).min(c.keep_recent_tokens);
    c.auto
        && !st.compacted
        && estimate >= c.threshold(context_window)
        && (estimate.saturating_sub(st.compacted_to) >= keep
            || estimate >= context_window.saturating_sub(u64::from(c.max_output_tokens)))
}

/// The text of a model call's answer, why it ended, and the tokens it took.
pub(super) async fn collect_text(
    provider: &dyn codezal_providers::Provider,
    req: &ModelRequest,
) -> Result<(String, Option<FinishReason>, Tokens), ProviderError> {
    let mut stream = provider.stream(req).await?;
    let mut text = String::new();
    let mut tokens = Tokens::default();
    while let Some(ev) = stream.next().await {
        match ev? {
            ModelEvent::TextDelta(t) => text.push_str(&t),
            ModelEvent::Usage {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            } => {
                tokens.input += input_tokens;
                tokens.output += output_tokens;
                tokens.cache_read += cache_read_tokens;
                tokens.cache_write += cache_write_tokens;
            }
            ModelEvent::Finished(r) => return Ok((text, Some(r), tokens)),
            _ => {}
        }
    }
    Ok((text, None, tokens))
}

impl Session {
    /// The focus of a `/compact [focus]` message, `Some(None)` for a bare `/compact`; `None` for any other
    /// message. A subagent's task is never taken as the command: it comes from a model, not from the user.
    pub(super) fn compact_command(&self, parts: &[Part]) -> Option<Option<String>> {
        if self.parent.is_some() || parts.len() != 1 {
            return None;
        }
        let Some(Part::Text { text }) = parts.first() else {
            return None;
        };
        let rest = text.trim().strip_prefix("/compact")?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let focus = rest.trim();
        Some((!focus.is_empty()).then(|| focus.to_string()))
    }

    /// Compacts because the user asked, and answers with what it did. Nothing goes into the history, so the
    /// request does not take the room it frees.
    pub(super) async fn compact_on_request(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        cancel: &CancellationToken,
        focus: Option<&str>,
    ) -> Result<PromptResponse, RpcError> {
        let model_override = self.state.lock().await.model.clone();
        let (provider, model) = eng.resolve(model_override.as_deref())?;
        let outcome = self
            .compact(eng, client, &provider, &model, cancel, Why::Asked { focus })
            .await;
        if cancel.is_cancelled() {
            return Ok(PromptResponse {
                stop_reason: StopReason::Cancelled,
                usage: None,
                meta: None,
            });
        }
        let text = match outcome {
            Compacted::Done { before, after } => {
                format!("Conversation compacted: about {before} → {after} tokens.")
            }
            Compacted::NotNeeded | Compacted::NothingToCut => {
                "There is nothing to compact yet.".to_string()
            }
            Compacted::Failed(e) => format!("Compaction failed: {e}"),
        };
        self.notify(
            client,
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text(text),
                message_id: None,
                meta: None,
            },
        );
        Ok(PromptResponse {
            stop_reason: StopReason::EndTurn,
            usage: None,
            meta: None,
        })
    }

    /// Summarises the older part of the history: on its own once the context passes the window minus the
    /// configured reserve, at once when the provider refused a request as too long or the user asked.
    pub(super) async fn compact(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        provider: &Arc<dyn codezal_providers::Provider>,
        model: &str,
        cancel: &CancellationToken,
        why: Why<'_>,
    ) -> Compacted {
        let done = self
            .compact_once(eng, client, provider, model, cancel, why)
            .await;
        // A summary that failed would fail the same way before every call, each paid for: the next is tried once
        // the history has grown by as much as a compaction keeps, then twice that after another failure, and so on
        // up to sixteen times. The size it starts from is measured as the check before each call measures it.
        match &done {
            Compacted::Done { .. } => self.state.lock().await.compaction_failures = 0,
            Compacted::Failed(_) if why == Why::Full => {
                let window = eng.context_window(self.state.lock().await.model.as_deref());
                let unmeasured = self.state.lock().await.context_tokens == 0;
                let overhead = if unmeasured {
                    self.overhead(eng, provider.as_ref(), window)
                } else {
                    0
                };
                let keep = (window / 5).min(eng.config.compaction.keep_recent_tokens);
                let mut st = self.state.lock().await;
                st.compaction_failures = st.compaction_failures.saturating_add(1);
                let growth = keep << (st.compaction_failures - 1).min(4);
                st.compacted_to = context_estimate(&st, overhead) + growth - keep;
            }
            _ => {}
        }
        done
    }

    async fn compact_once(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        provider: &Arc<dyn codezal_providers::Provider>,
        model: &str,
        cancel: &CancellationToken,
        why: Why<'_>,
    ) -> Compacted {
        let focus = match why {
            Why::Asked { focus } => focus,
            Why::Full | Why::TooLong => None,
        };
        // What every request carries besides the history. The check before each call needs it only where no call
        // has measured the context yet, and building the system prompt reads files, so it is not worked out for
        // nothing.
        let unmeasured = self.state.lock().await.context_tokens == 0;
        let model_override = self.state.lock().await.model.clone();
        let window = eng.context_window(model_override.as_deref());
        let overhead =
            (unmeasured || why != Why::Full).then(|| self.overhead(eng, provider.as_ref(), window));
        let (items, due) = {
            let st = self.state.lock().await;
            (
                st.items.clone(),
                compaction_due(&st, &eng.compaction(), window, overhead.unwrap_or(0)),
            )
        };
        if why == Why::Full && !due {
            return Compacted::NotNeeded;
        }
        let overhead = overhead.unwrap_or_else(|| self.overhead(eng, provider.as_ref(), window));
        // What a call measured against what the estimate gives the same request: what clearing or a summary leaves
        // is told in measured tokens, so that neither counts on room it does not free.
        let scale = {
            let mut st = self.state.lock().await;
            if let Some(scale) = measured_scale(&st, overhead) {
                st.scale = scale;
            }
            st.scale
        };
        // Clearing old tool output first, when it frees enough, spares a summary and its model call.
        if why == Why::Full {
            if let Some(done) = self
                .clear_old_output(eng, client, &items, overhead, window, scale)
                .await
            {
                return done;
            }
        }
        let keep = (window / 5).min(eng.config.compaction.keep_recent_tokens) as usize;
        let Some((split, summarised, kept)) = crate::compact::split_point(&items, keep)
            .and_then(|split| {
                let (head, tail) = items.split_at_checked(split)?;
                Some((split, head, tail))
            })
            .filter(|(_, head, _)| crate::compact::anything_to_summarise(head))
        else {
            return Compacted::NothingToCut;
        };
        let before: usize = overhead + items.iter().map(crate::compact::estimate).sum::<usize>();
        let previous = crate::compact::previous_summary(summarised);
        let request = crate::compact::request_in_progress(&items, split);
        // The transcript can itself be too long when the configured window is larger than the model's real one;
        // then it is sent again with less room, each time shortened further.
        let room = ((window as usize) * 6 / 10)
            .saturating_sub(previous.map_or(0, crate::compact::text_tokens));
        // Summarising needs little reasoning; where the session reasons at a level, the summary is asked at the
        // lowest, so that reasoning leaves the notes their room.
        let effort = {
            let st = self.state.lock().await;
            st.thinking.clone().or_else(|| eng.config.thinking.clone())
        }
        .map(|_| "low".to_string());
        // Where the provider holds the conversation's cache, the summary is asked at its end: the request the turn
        // sends, with the instruction after it, reads the history from the cache at a fraction of its price, where a
        // transcript under a summariser's own prompt pays for all of it again. With no cache known to be there (the
        // first call after a pause, a `/compact` between turns), writing one for a history about to be replaced
        // would cost more than the transcript. A history too long for the model, or an answer that is not notes,
        // goes the transcript's way.
        let cached = if why != Why::TooLong
            && provider.caches_marked_prompt()
            && self.cache_is_warm(model)
        {
            match self
                .summary_from_cache(eng, client, provider, model, cancel, focus, kept)
                .await
            {
                Ok(notes) => notes,
                Err(cancelled) => return cancelled,
            }
        } else {
            None
        };
        let mut max_tokens = eng.config.max_output_tokens.min(SUMMARY_MAX_TOKENS);
        let mut widened = false;
        let mut attempt = 0;
        let notes = if let Some(notes) = cached {
            notes
        } else {
            loop {
                let Some(percent) = SUMMARY_ROOM_PERCENT.get(attempt) else {
                    return Compacted::Failed("the summary request stayed too long".into());
                };
                let budget = room * percent / 100;
                attempt += 1;
                let transcript = crate::compact::transcript(summarised, budget);
                let req = ModelRequest {
                    model: model.into(),
                    system: crate::compact::SUMMARISER_SYSTEM.into(),
                    items: vec![Item::user_text(crate::compact::summary_request(
                        previous,
                        &transcript,
                        focus,
                    ))],
                    tools: Vec::new(),
                    max_tokens,
                    cache_key: Some(self.id.clone()),
                    effort: effort.clone(),
                    cache_hour: false,
                };
                let summary = tokio::select! {
                    s = collect_text(provider.as_ref(), &req) => s,
                    _ = cancel.cancelled() => return Compacted::Failed("cancelled".into()),
                };
                // The summary is paid for whether or not it is used.
                if let Ok((_, _, tokens)) = &summary {
                    let model_override = self.state.lock().await.model.clone();
                    let provider_id = eng.provider_id(model_override.as_deref());
                    self.charge(eng, provider_id.as_deref(), model, *tokens)
                        .await;
                }
                match summary {
                    // Notes cut off by the length limit lose their last sections, the next steps among them. Reasoning
                    // may have taken the limit: it is asked again once with more room, the transcript as it was.
                    Ok((_, Some(FinishReason::Length), _)) if !widened => {
                        widened = true;
                        max_tokens = max_tokens.saturating_mul(SUMMARY_WIDEN);
                        attempt -= 1;
                        tracing::warn!(
                            "the summary was cut off at its length limit; asking with more room"
                        );
                    }
                    Ok((_, Some(FinishReason::Length), _)) => {
                        return Compacted::Failed(
                            "the summary was cut off at its length limit".into(),
                        )
                    }
                    Ok((s, _, _)) if !s.trim().is_empty() => break s,
                    Ok(_) => return Compacted::Failed("the summary came back empty".into()),
                    Err(e) if e.is_context_overflow() && attempt < SUMMARY_ROOM_PERCENT.len() => {
                        tracing::warn!(
                            "the summary request was too long; retrying with less of the history"
                        );
                    }
                    Err(e) => {
                        tracing::warn!("compaction failed: {e}");
                        return Compacted::Failed(e.to_string());
                    }
                }
            }
        };
        let turn_changes = self.turn_changes(eng, summarised).await;
        let (read_files, changed_files) =
            crate::compact::files_touched(summarised, &turn_changes, &self.cwd);
        let mut new_items = vec![Item::Summary {
            text: notes.trim().to_string(),
            request,
            read_files,
            changed_files,
            turn_checkpoint: crate::compact::turn_checkpoint(&items, split),
        }];
        new_items.extend(crate::compact::without_reasoning(kept));
        if let Err(e) = eng.store.rewrite(&self.id, &new_items) {
            tracing::error!("session {}: cannot write compaction: {e:#}", self.id);
            return Compacted::Failed(format!("cannot write the session file: {e:#}"));
        }
        let after: usize = overhead
            + new_items
                .iter()
                .map(crate::compact::estimate)
                .sum::<usize>();
        let (before, after) = (
            scaled(before, scale) as usize,
            scaled(after, scale) as usize,
        );
        let mut st = self.state.lock().await;
        // Items added while the summary was written (none in practice: this runs inside the turn) are kept.
        let start = items.len().min(st.items.len());
        let extra: Vec<Item> = st.items.drain(start..).collect();
        st.items = new_items;
        st.items.extend(extra);
        st.context_tokens = 0;
        st.context_len = 0;
        st.compacted = true;
        st.compacted_to = after as u64;
        drop(st);
        // The client's context meter would otherwise show the old size until the next call.
        self.notify(
            client,
            SessionUpdate::UsageUpdate {
                used: after as u64,
                size: window,
                cost: self.cost().await,
                meta: None,
            },
        );
        // One the user asked for is reported by the caller, as the answer to the request.
        if !matches!(why, Why::Asked { .. }) {
            self.notify(
                client,
                SessionUpdate::AgentThoughtChunk {
                    content: ContentBlock::text(format!(
                        "[Earlier conversation summarised to free context: about {before} → {after} tokens]"
                    )),
                    message_id: None,
                    meta: None,
                },
            );
        }
        Compacted::Done { before, after }
    }

    /// Notes asked at the end of the conversation as the turn sends it, so that the provider reads it from its
    /// cache: the same system prompt, tools, reasoning level and history, and the instruction as one more message.
    /// `None` when they did not come back whole, for the transcript's way to try; `Err` when cancelled.
    #[allow(clippy::too_many_arguments)]
    async fn summary_from_cache(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        provider: &Arc<dyn Provider>,
        model: &str,
        cancel: &CancellationToken,
        focus: Option<&str>,
        kept: &[Item],
    ) -> Result<Option<String>, Compacted> {
        let model_override = self.state.lock().await.model.clone();
        let provider_id = eng.provider_id(model_override.as_deref());
        let mut req = self
            .turn_request(eng, client, provider, provider_id.as_deref(), model)
            .await;
        req.items.push(Item::user_text(cached_summary_request(
            focus,
            kept_from(kept),
        )));
        // The reasoning level stays the turn's, as another one would not read the cache; the limit leaves it room.
        req.max_tokens = eng
            .config
            .max_output_tokens
            .min(SUMMARY_MAX_TOKENS * SUMMARY_WIDEN);
        let answer = tokio::select! {
            a = collect_text(provider.as_ref(), &req) => a,
            _ = cancel.cancelled() => return Err(Compacted::Failed("cancelled".into())),
        };
        if let Ok((_, _, mut tokens)) = &answer {
            tokens.hour = req.cache_hour;
            self.charge(eng, provider_id.as_deref(), model, tokens)
                .await;
        }
        match answer {
            Ok((notes, Some(FinishReason::Stop) | None, _)) if looks_like_notes(&notes) => {
                Ok(Some(notes))
            }
            Ok((_, finish, _)) => {
                tracing::warn!("the summary at the conversation's end came back as {finish:?}; sending the transcript");
                Ok(None)
            }
            Err(e) => {
                tracing::warn!(
                    "the summary at the conversation's end failed ({e}); sending the transcript"
                );
                Ok(None)
            }
        }
    }

    /// Clears the output of older tool calls ([`crate::old_output`]) when that leaves room for as much growth as a
    /// compaction keeps; `None`, with nothing changed, when it does not, and a summary is needed after all.
    async fn clear_old_output(
        &self,
        eng: &Engine,
        client: &Arc<dyn Client>,
        items: &[Item],
        overhead: usize,
        window: u64,
        scale: f64,
    ) -> Option<Compacted> {
        let cleared = crate::old_output::clear(items)?;
        let size =
            |items: &[Item]| overhead + items.iter().map(crate::compact::estimate).sum::<usize>();
        let (before, after) = (size(items), size(&cleared));
        let keep = (window / 5).min(eng.config.compaction.keep_recent_tokens);
        if !clearing_leaves_room(after, scale, keep, eng.compaction().threshold(window)) {
            return None;
        }
        let (before, after) = (
            scaled(before, scale) as usize,
            scaled(after, scale) as usize,
        );
        if let Err(e) = eng.store.rewrite(&self.id, &cleared) {
            tracing::error!(
                "session {}: cannot write the cleared output: {e:#}",
                self.id
            );
            return None;
        }
        let mut st = self.state.lock().await;
        let start = items.len().min(st.items.len());
        let extra: Vec<Item> = st.items.drain(start..).collect();
        st.items = cleared;
        st.items.extend(extra);
        st.context_tokens = 0;
        st.context_len = 0;
        st.compacted = true;
        st.compacted_to = after as u64;
        drop(st);
        self.notify(
            client,
            SessionUpdate::UsageUpdate {
                used: after as u64,
                size: window,
                cost: self.cost().await,
                meta: None,
            },
        );
        self.notify(
            client,
            SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::text(format!(
                    "[Output of earlier tool calls cleared to free context: about {before} → {after} tokens]"
                )),
                message_id: None,
                meta: None,
            },
        );
        Some(Compacted::Done { before, after })
    }

    /// About how many tokens a request carries besides the history: the system prompt and the tool definitions it
    /// declares, for a context window of `window`.
    pub(super) fn overhead(&self, eng: &Engine, provider: &dyn Provider, window: u64) -> usize {
        // Counted with the longest words it may have: plan mode's, those about waiting and about pictures.
        let tools = self.declared_tools(
            eng,
            offered(
                &self.registry(),
                provider,
                eng.config.web_search,
                eng.search_engine().as_ref(),
                eng.advisor_model().is_some(),
            ),
            window,
        );
        crate::compact::overhead_tokens(&self.system_prompt(eng, true, true, true), &tools)
    }

    /// Drops every reasoning block from the history, for when the provider refuses them; returns whether there
    /// were any. The model then goes on without the reasoning those blocks carried.
    pub(super) async fn strip_reasoning(&self, eng: &Engine) -> bool {
        let mut st = self.state.lock().await;
        let items = crate::compact::without_reasoning(&st.items);
        if items.len() == st.items.len() {
            return false;
        }
        if let Err(e) = eng.store.rewrite(&self.id, &items) {
            tracing::error!(
                "session {}: cannot write the history without reasoning: {e:#}",
                self.id
            );
        }
        tracing::warn!("session {}: the provider refused earlier reasoning blocks; sending the history without them", self.id);
        st.items = items;
        true
    }
}

/// The start of the first message of the user's that compaction keeps word for word, to point the notes at where
/// the kept part begins.
fn kept_from(kept: &[Item]) -> Option<String> {
    kept.iter().find_map(|item| match item {
        Item::User { content, .. } => content.iter().find_map(|p| match p {
            Part::Text { text } if !text.trim().is_empty() => {
                Some(text.trim().chars().take(KEPT_QUOTE_CHARS).collect())
            }
            _ => None,
        }),
        _ => None,
    })
}

/// Whether an answer is notes in the format asked for, rather than the model answering the user or going on with
/// the task: it has at least one of the headings.
fn looks_like_notes(answer: &str) -> bool {
    answer.lines().any(|line| {
        let line = line.trim();
        line.starts_with("## ")
            && crate::compact::NOTES_FORMAT
                .lines()
                .any(|h| h.trim() == line)
    })
}

/// How much of the first kept message the instruction quotes.
const KEPT_QUOTE_CHARS: usize = 160;

/// The instruction added at the end of the conversation for notes on it ([`Session::summary_from_cache`]).
fn cached_summary_request(focus: Option<&str>, kept_from: Option<String>) -> String {
    let mut out = String::from(
        "Stop the task here. The conversation above is about to be replaced by working notes, for you to \
continue with nothing but them and the newest part of the conversation. Do not answer the user, carry on with the \
task, or call tools: reply with the notes only.\n\n\
Where the conversation starts with a summary of the earlier conversation, write one new set of notes that covers \
both: keep what still holds, move work that is now done to Finished, replace the next steps, and drop what no \
longer matters.\n\n",
    );
    match kept_from {
        Some(start) => {
            out.push_str("The part of the conversation from the user's message that begins \"");
            out.push_str(&start);
            out.push_str("\" onward stays after the notes word for word: the notes need not retell it.\n\n");
        }
        None => out.push_str(
            "The newest exchanges stay after the notes word for word: the notes need not retell them.\n\n",
        ),
    }
    out.push_str(crate::compact::NOTES_FORMAT);
    if let Some(focus) = focus.map(str::trim).filter(|f| !f.is_empty()) {
        out.push_str("\n\nThe user asked the notes to concentrate on this: ");
        out.push_str(focus);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::config::MODE_ASK;

    use super::*;

    #[test]
    fn what_a_call_measured_corrects_the_estimate() {
        let mut st = State::new(vec![], None, MODE_ASK.into());
        // 400 tokens of history by the estimate and 100 of system prompt and tools; the call measured 1000.
        st.items = vec![
            Item::user_text("x".repeat(800)),
            Item::user_text("y".repeat(800)),
        ];
        assert_eq!(measured_scale(&st, 100), None, "nothing measured yet");
        st.context_tokens = 1000;
        st.context_len = 2;
        let scale = measured_scale(&st, 100).unwrap();
        assert!((scale - 2.0).abs() < 1e-9, "{scale}");
        // Output added after the call counts at the same rate.
        st.scale = scale;
        st.items.push(Item::user_text("z".repeat(400)));
        assert_eq!(context_estimate(&st, 100), 1000 + 200);
        // A wild measurement is held within bounds.
        st.context_tokens = 1_000_000;
        assert_eq!(measured_scale(&st, 100), Some(SCALE_BOUNDS.1));
    }

    #[test]
    fn clearing_counts_what_it_leaves_in_measured_tokens() {
        // Clearing leaves 170K by the estimate: room under a 200K line with 20K kept, until each token turns out
        // to be two.
        assert!(clearing_leaves_room(170_000, 1.0, 20_000, 200_000));
        assert!(!clearing_leaves_room(170_000, 2.0, 20_000, 200_000));
        assert!(clearing_leaves_room(80_000, 2.0, 20_000, 200_000));
    }

    #[test]
    fn notes_are_told_from_an_answer_to_the_user_by_their_headings() {
        assert!(looks_like_notes(
            "## Task\n- move the parser\n\n## Next steps\n1. run the tests"
        ));
        assert!(looks_like_notes(
            "Here you go.\n\n## State of the work\n- Finished: the parser"
        ));
        assert!(!looks_like_notes("Done."));
        assert!(!looks_like_notes("## Plan\nI'll read the file next."));
        assert!(!looks_like_notes(""));
    }

    #[test]
    fn reads_the_compact_command_and_its_focus() {
        let mut s = Session::new(
            "s".into(),
            PathBuf::from("/tmp"),
            vec![],
            None,
            MODE_ASK.into(),
        );
        let text = |t: &str| vec![Part::Text { text: t.into() }];
        assert_eq!(s.compact_command(&text("/compact")), Some(None));
        assert_eq!(
            s.compact_command(&text("  /compact  keep the parser plan \n")),
            Some(Some("keep the parser plan".into()))
        );
        assert_eq!(s.compact_command(&text("/compaction please")), None);
        assert_eq!(s.compact_command(&text("please /compact")), None);
        let with_picture = vec![
            Part::Text {
                text: "/compact".into(),
            },
            Part::Image {
                mime_type: "image/png".into(),
                data: "AAAA".into(),
            },
        ];
        assert_eq!(s.compact_command(&with_picture), None);
        s.parent = Some("p".into());
        assert_eq!(s.compact_command(&text("/compact")), None);
    }

    #[test]
    fn compaction_counts_what_came_after_the_last_call() {
        let c = crate::config::Compaction {
            auto: true,
            reserve_tokens: Some(200),
            limit_tokens: None,
            keep_recent_tokens: 100,
            max_output_tokens: 0,
        };
        let mut st = State::new(vec![], None, MODE_ASK.into());
        st.items = vec![
            Item::user_text("x".repeat(400)),
            Item::user_text("y".repeat(400)),
        ];
        // Nothing measured yet: the whole history is estimated (200 tokens), with the system prompt and tools.
        assert_eq!(context_estimate(&st, 0), 200);
        assert!(!compaction_due(&st, &c, 1000, 0));
        assert!(compaction_due(&st, &c, 400, 0));
        assert_eq!(context_estimate(&st, 650), 850);
        assert!(compaction_due(&st, &c, 1000, 650));

        // A call measured the first item, system prompt and tools included; a large tool output after it pushes
        // the context over the line.
        st.context_tokens = 700;
        st.context_len = 1;
        assert_eq!(context_estimate(&st, 650), 800);
        assert!(compaction_due(&st, &c, 1000, 0));

        // Not again before a call has measured the compacted history, and never with auto off.
        st.compacted = true;
        assert!(!compaction_due(&st, &c, 1000, 0));
        st.compacted = false;
        let off = crate::config::Compaction { auto: false, ..c };
        assert!(!compaction_due(&st, &off, 1000, 0));

        // A compaction that left the context near the line (800 of 1000, the line at 800) is not followed by
        // another until the history has grown by what a compaction keeps (100): until then there is little to
        // summarise.
        st.compacted_to = 750;
        assert!(!compaction_due(&st, &c, 1000, 0));
        st.context_tokens = 850;
        assert!(compaction_due(&st, &c, 1000, 0));
        // Nor is the longest answer left without room: with 100 of it, past 900 a compaction is due whatever came
        // before.
        let answers = crate::config::Compaction {
            max_output_tokens: 100,
            ..c
        };
        st.compacted_to = 880;
        st.context_tokens = 700;
        assert!(!compaction_due(&st, &answers, 1000, 0));
        st.context_tokens = 810;
        assert!(compaction_due(&st, &answers, 1000, 0));
    }
}
