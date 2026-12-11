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

/// The last model call of a session's turn: the request, again, keeps its cache alive.
pub(crate) struct LastCall {
    pub provider: Arc<dyn Provider>,
    pub provider_id: Option<String>,
    pub req: ModelRequest,
    /// When it was sent: the cache's five minutes count from the start of a request.
    pub sent: Instant,
}

impl Session {
    /// Sets how many minutes after the coming turn its cache is kept alive; `None` leaves it to the config.
    pub fn keep_warm_for(&self, minutes: Option<u64>) {
        if let Ok(mut m) = self.warm_for.lock() {
            *m = minutes;
        }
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

    /// Keeps `req` as the turn's last call, when its cache may be kept alive after the turn.
    pub(crate) fn note_call(
        &self,
        eng: &Engine,
        provider: &Arc<dyn Provider>,
        provider_id: Option<&str>,
        req: &ModelRequest,
    ) {
        if self.warm_minutes(eng) == 0 {
            return;
        }
        if let Ok(mut last) = self.last_call.lock() {
            *last = Some(LastCall {
                provider: provider.clone(),
                provider_id: provider_id.map(str::to_string),
                req: req.clone(),
                sent: Instant::now(),
            });
        }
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
        self.stop_keeping_warm();
        let token = CancellationToken::new();
        if let Ok(mut w) = self.warm.lock() {
            *w = Some(token.clone());
        }
        let until = Instant::now() + Duration::from_secs(minutes * 60);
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
