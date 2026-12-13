//! Subagents run in the background (`background: true`): the call returns at once and the parent's turn goes on
//! or ends; the subagent's answer comes to the parent later as news, which wakes the session when it is idle
//! ([`crate::session::wake`]).
//!
//! No one can be asked for a background subagent: its call has ended, so a question would have nowhere to show.
//! What would be asked is refused and the model's questions are its own to decide, as for a client that runs
//! unattended. Its work is not streamed under the parent's call, which has finished; its session holds it.
//!
//! A background run stops when its session is closed, when the person stops the session while no turn runs, when
//! the session is put in plan mode (which changes nothing, so a subagent writing in the background would break
//! it), or on its own with `_codezal/session/stop_subagent` and its call id. Another mode reaches it at once, so a
//! session put back to asking does not leave a subagent writing unasked.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex, Weak};

use codezal_protocol::{
    QuestionRequest, QuestionResponse, RequestPermissionRequest, RequestPermissionResponse,
    RpcError, SessionNotification,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::session::Session;
use crate::{Asking, Client};

/// How the model is told that a background subagent finished; its answer follows.
pub(crate) const NOTE: &str = "[Background subagent finished: ";
/// Most background subagents one session runs at once: each is model calls that cost while no one watches.
pub(crate) const MAX_RUNNING: usize = 4;
/// What a background subagent is told before its task.
pub(crate) const TOLD: &str = "[You work in the background: no one can be asked or answer you until you finish. \
A step that would need the user's permission is refused; say in your answer what is left for them to do.]\n\n";

/// A session's background subagents: what stops each, and the answers of those that finished and were not told
/// yet.
#[derive(Default)]
pub(crate) struct Background {
    running: StdMutex<HashMap<String, (CancellationToken, Weak<Session>)>>,
    done: StdMutex<Vec<String>>,
    news: Arc<Notify>,
}

impl Background {
    /// How many run now.
    pub(crate) fn running(&self) -> usize {
        self.running.lock().map_or(0, |r| r.len())
    }

    pub(crate) fn started(&self, call_id: &str, stop: CancellationToken, child: &Arc<Session>) {
        if let Ok(mut r) = self.running.lock() {
            r.insert(call_id.to_string(), (stop, Arc::downgrade(child)));
        }
    }

    /// The subagents that run now.
    pub(crate) fn children(&self) -> Vec<Arc<Session>> {
        self.running.lock().map_or_else(
            |_| Vec::new(),
            |r| r.values().filter_map(|(_, c)| c.upgrade()).collect(),
        )
    }

    /// One finished: its note waits to be told, and the waiter hears of it.
    pub(crate) fn finished(&self, call_id: &str, note: String) {
        if let Ok(mut r) = self.running.lock() {
            r.remove(call_id);
        }
        if let Ok(mut d) = self.done.lock() {
            d.push(note);
        }
        self.news.notify_one();
    }

    /// Stops the one a call started; false when none of that call runs.
    pub(crate) fn stop(&self, call_id: &str) -> bool {
        let stop = self
            .running
            .lock()
            .ok()
            .and_then(|r| r.get(call_id).map(|(t, _)| t.clone()));
        stop.map(|t| t.cancel()).is_some()
    }

    pub(crate) fn stop_all(&self) {
        if let Ok(r) = self.running.lock() {
            for (t, _) in r.values() {
                t.cancel();
            }
        }
    }

    pub(crate) fn has_news(&self) -> bool {
        self.done.lock().is_ok_and(|d| !d.is_empty())
    }

    /// The notes of those that finished, taken so each is told once.
    pub(crate) fn take(&self) -> Vec<String> {
        self.done
            .lock()
            .map(|mut d| std::mem::take(&mut *d))
            .unwrap_or_default()
    }

    /// Signalled when one finishes.
    pub(crate) fn news(&self) -> Arc<Notify> {
        self.news.clone()
    }
}

/// The client of a background subagent: told nothing, and refusing what would be asked.
pub(crate) struct Behind;

#[async_trait::async_trait]
impl Client for Behind {
    fn notify(&self, _n: SessionNotification) {}
    async fn request_permission(
        &self,
        _req: RequestPermissionRequest,
    ) -> Result<RequestPermissionResponse, RpcError> {
        Err(RpcError::invalid_request(
            "a background subagent cannot ask the user",
        ))
    }
    fn asking(&self) -> Asking {
        Asking::Nobody
    }
    async fn question(&self, _req: QuestionRequest) -> Result<QuestionResponse, RpcError> {
        Err(RpcError::invalid_request(
            "a background subagent cannot ask the user",
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_run_is_told_once_and_no_longer_counted() {
        let b = Background::default();
        let stop = CancellationToken::new();
        let child = Arc::new(Session::new(
            "s".into(),
            std::env::temp_dir(),
            Vec::new(),
            None,
            String::new(),
        ));
        b.started("c1", stop.clone(), &child);
        b.started("c2", CancellationToken::new(), &child);
        assert_eq!(b.children().len(), 2);
        assert_eq!(b.running(), 2);
        assert!(b.stop("c1") && stop.is_cancelled());
        assert!(!b.stop("nope"));
        b.finished("c1", format!("{NOTE}x]"));
        assert_eq!(b.running(), 1);
        assert!(b.has_news());
        assert_eq!(b.take(), vec![format!("{NOTE}x]")]);
        assert!(!b.has_news() && b.take().is_empty());
    }
}
