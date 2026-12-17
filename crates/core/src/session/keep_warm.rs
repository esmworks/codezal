//! Keeping the provider's cache of a conversation alive between turns. A provider that caches prompts keeps an
//! entry for five minutes from the start of the last request that wrote or read it; a person who answers after
//! that finds it gone, and the next call writes the whole context to the cache again, at more than the price of
//! reading it many times. So for a while after a turn, a little before the entry would go, the turn's last request
//! is sent again for nothing but its prompt ([`Provider::keep_warm`]), which reads the entry and starts its five
//! minutes again.
//!
//! How long is the turn's to say (`_meta.codezal.keepCacheWarm` of `session/prompt`, in minutes), or the config's
//! `keepCacheWarm`; a turn a client runs on its own, such as a scheduled one, can ask for none. Keeping stops when
//! the next turn starts, when the time is up, at the first request that fails, and at the first that did not read
//! the cache: one that wrote it again costs as much as the turn would, and the next would too.
//!
//! A turn may instead ask its prompt cached for an hour (`_meta.codezal.cacheTtl` of `session/prompt`, `"1h"`): writing
//! it costs twice the input price, against a quarter more for five minutes, and pays when the person comes back after
//! five minutes to an hour; such a turn needs no keeping after it. A session's turns keep one lifetime, as a wake
//! does the prompt's before it.
//!
//! Inside a turn the same goes on while its tools run, whatever the turn asked: a tool that waits on a person, on
//! another agent or on a long command can outlast the five minutes, and the call after it is certain to come. A
//! request is sent only once a wait has lasted [`EVERY`], so most tool calls send none.

use std::sync::Arc;
use std::time::Duration;

use codezal_providers::{ModelRequest, Provider};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::Session;
use crate::prices::Tokens;
use crate::Engine;

/// How often the cache is kept alive: under its five minutes, with room for a request that starts late.
pub const EVERY: Duration = Duration::from_secs(4 * 60);

/// How long before a cache would go it is no longer counted on: a request takes a while to reach the provider.
const WARM_MARGIN: Duration = Duration::from_secs(30);
/// The longest a turn's tools are waited on with the cache kept alive.
const WHILE_TOOLS_MAX: Duration = Duration::from_secs(30 * 60);

/// The last model call of a session's turn: the request, again, keeps its cache alive.
#[derive(Clone)]
pub(crate) struct LastCall {
    pub provider: Arc<dyn Provider>,
    pub provider_id: Option<String>,
    pub req: ModelRequest,
    /// When it was sent: the cache's five minutes count from the start of a request.
    pub sent: Instant,
    /// Whether its usage said the provider wrote or read a cache for it.
    pub cached: bool,
}

impl Session {
    /// Sets how many minutes after the coming turn its cache is kept alive; `None` leaves it to the config.
    pub fn keep_warm_for(&self, minutes: Option<u64>) {
        if let Ok(mut m) = self.warm_for.lock() {
            *m = minutes;
        }
    }

    /// Sets whether the coming turn's prompt is cached for an hour rather than five minutes.
    pub fn cache_hour_for(&self, hour: bool) {
        self.hour_cache
            .store(hour, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the current turn's prompt is cached for an hour; a subagent's is cached for five minutes, as its
    /// calls follow each other.
    pub(crate) fn cache_hour(&self) -> bool {
        self.parent.is_none() && self.hour_cache.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Minutes the current turn's cache is to be kept alive after it; a subagent's never is.
    pub(crate) fn warm_minutes(&self, eng: &Engine) -> u64 {
        if self.parent.is_some() {
            return 0;
        }
        self.warm_for
            .lock()
            .ok()
            .and_then(|m| *m)
            .unwrap_or(eng.config.keep_cache_warm)
    }

    /// Keeps `req` as the turn's last call, whose cache is kept alive while its tools run and, when the turn asks,
    /// after it.
    pub(crate) fn note_call(
        &self,
        provider: &Arc<dyn Provider>,
        provider_id: Option<&str>,
        req: &ModelRequest,
    ) {
        if let Ok(mut last) = self.last_call.lock() {
            *last = Some(LastCall {
                provider: provider.clone(),
                provider_id: provider_id.map(str::to_string),
                req: req.clone(),
                sent: Instant::now(),
                cached: false,
            });
        }
    }

    /// Notes that the last call's usage reported a cache written or read for it.
    pub(crate) fn note_cache_used(&self) {
        if let Ok(mut last) = self.last_call.lock() {
            if let Some(last) = last.as_mut() {
                last.cached = true;
            }
        }
    }

    /// Whether the provider is known to hold `model`'s cache of this turn's last call: the call reported a cache
    /// and was sent well within the cache's lifetime. Between turns nothing is known, as the last call is let go.
    pub(crate) fn cache_is_warm(&self, model: &str) -> bool {
        let Some(last) = self.last_call.lock().ok().and_then(|l| l.clone()) else {
            return false;
        };
        let lifetime = Duration::from_secs(if last.req.cache_hour { 3600 } else { 300 });
        last.cached && last.req.model == model && last.sent.elapsed() + WARM_MARGIN < lifetime
    }

    /// Stops keeping the cache alive: a turn starts, or the session closes.
    pub(crate) fn stop_keeping_warm(&self) {
        if let Ok(mut w) = self.warm.lock() {
            if let Some(token) = w.take() {
                token.cancel();
            }
        }
    }

    /// Starts keeping the cache of the turn that just ended alive, for as long as it asked.
    pub(crate) fn keep_warm_after_turn(self: &Arc<Self>, eng: &Arc<Engine>) {
        let minutes = self.warm_minutes(eng);
        self.keep_warm_for(None);
        let Some(last) = self.last_call.lock().ok().and_then(|mut l| l.take()) else {
            return;
        };
        if minutes == 0 {
            return;
        }
        self.keep_warm_until(
            eng,
            last,
            Instant::now() + Duration::from_secs(minutes * 60),
        );
    }

    /// Starts keeping the cache of the turn's last call alive while its tools run; [`Session::stop_keeping_warm`]
    /// stops it when they are done.
    pub(crate) fn keep_warm_while_tools(self: &Arc<Self>, eng: &Arc<Engine>) {
        let Some(last) = self.last_call.lock().ok().and_then(|l| l.clone()) else {
            return;
        };
        self.keep_warm_until(eng, last, Instant::now() + WHILE_TOOLS_MAX);
    }

    /// Sends `last` again a little before its cache would go, until `until`.
    fn keep_warm_until(self: &Arc<Self>, eng: &Arc<Engine>, last: LastCall, until: Instant) {
        self.stop_keeping_warm();
        let token = CancellationToken::new();
        if let Ok(mut w) = self.warm.lock() {
            *w = Some(token.clone());
        }
        let every = eng.config.keep_warm_every;
        let (s, eng) = (self.clone(), eng.clone());
        tokio::spawn(async move {
            let mut last = last;
            loop {
                let due = last.sent + every;
                if due >= until {
                    return;
                }
                tokio::select! {
                    _ = tokio::time::sleep_until(due) => {}
                    _ = token.cancelled() => return,
                }
                let sent = Instant::now();
                let used = tokio::select! {
                    r = last.provider.keep_warm(&last.req) => r,
                    _ = token.cancelled() => return,
                };
                match used {
                    Ok(Some(u)) => {
                        let t = Tokens {
                            input: u.input_tokens,
                            output: 0,
                            cache_read: u.cache_read_tokens,
                            cache_write: u.cache_write_tokens,
                            hour: last.req.cache_hour,
                        };
                        s.charge(&eng, last.provider_id.as_deref(), &last.req.model, t)
                            .await;
                        if u.cache_read_tokens * 2 < u.input_tokens {
                            tracing::info!(
                                "session {}: the cache was gone ({} of {} tokens read); not keeping it",
                                s.id,
                                u.cache_read_tokens,
                                u.input_tokens
                            );
                            return;
                        }
                        last.sent = sent;
                    }
                    Ok(None) => return,
                    Err(e) => {
                        tracing::warn!("session {}: keeping the cache alive failed: {e}", s.id);
                        return;
                    }
                }
            }
        });
    }
}
