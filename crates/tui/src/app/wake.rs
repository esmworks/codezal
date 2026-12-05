//! Turns the agent starts: when a session with no turn running has news for the model (a background command ended
//! on its own, or the alarm the model set went off), the agent says so and the TUI asks for a turn for it, at once
//! when nothing runs, else when the running turn ends. The news shows as a message of its own, which the agent sends.

use super::*;

impl App {
    /// The agent says session `session_id` has news.
    pub(super) fn on_wakeup(&mut self, session_id: String) {
        if self.session.as_deref() != Some(session_id.as_str()) {
            return;
        }
        if self.turn == Turn::Idle {
            self.wake();
        } else {
            // The running turn may take the news itself; if it does not, the agent says so again when it ends, so
            // this only bridges a wakeup told just before the answer that ends the turn.
            self.wake_pending = Some(session_id);
        }
    }

    /// Starts the turn for the news a wakeup told of, if it was for the session open now.
    pub(super) fn wake_if_pending(&mut self) {
        let pending = self.wake_pending.take();
        if self.turn == Turn::Idle && pending.is_some() && pending == self.session {
            self.wake();
        }
    }

    fn wake(&mut self) {
        let Some(sid) = self.session.clone() else {
            return;
        };
        self.wake_pending = None;
        // The news comes as the user's message, at the end of the transcript.
        self.time_turn(self.entries.len());
        self.turn = Turn::Running;
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(method::SESSION_WAKE, json!({"sessionId": sid}))
                .await;
            let _ = tx.send(Done::Prompt(r));
        });
    }

    /// Asks the agent to take back the alarm the model set.
    pub(super) fn cancel_alarm(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(method::SESSION_CANCEL_ALARM, json!({"sessionId": session}))
                .await;
            let _ = tx.send(Done::Stopped(r));
        });
    }
}
