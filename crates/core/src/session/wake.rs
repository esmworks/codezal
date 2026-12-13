//! Waking a session that has no turn running, for news the model should hear: a background command that ended on
//! its own, a background subagent's answer, or the alarm the model set with `schedule_wakeup`.
//!
//! The agent cannot start a turn itself: a client shows a turn while its request runs, and stops it by the
//! session. So a waiter per session tells the client (`_codezal/session/wakeup`) when the session is idle and has
//! news, and the client asks for the turn (`_codezal/session/wake`) when it is ready for one. A turn that runs
//! meanwhile takes the news before its next model call, so news is told once, whichever turn takes it. Only a
//! client that says it wakes gets a waiter, and only it lets the model set an alarm: elsewhere (`codezal exec`,
//! other ACP clients) nothing would start the turn.
//!
//! The alarm lives as long as the session is open; it is not stored, as background commands are not.
//!
//! Two things keep the agent from waking on its own when it should not: a turn the person stopped is not followed
//! by one for news that came before the stop, as they stopped the agent on purpose; and after
//! [`MAX_WAKES_IN_A_ROW`] woken turns with no message from the person between them, the news waits for their next
//! message, so a model that sets an alarm each time it wakes does not run up cost for ever while no one watches.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use codezal_protocol::{ContentBlock, PromptResponse, RpcError, SessionUpdate, StopReason};
use codezal_providers::{Part, ToolSpec};
use codezal_tools::{Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{EndTurn, Session, TurnStart};
use crate::{Client, Engine};

pub const NAME: &str = "schedule_wakeup";
/// The shortest and longest wait an alarm takes, in seconds: shorter waits are for `bash_output` or `sleep` in
/// the turn, and a day is as long as an open session is likely to be kept.
pub const MIN_DELAY_SECS: u64 = 30;
pub const MAX_DELAY_SECS: u64 = 24 * 60 * 60;
/// The longest note kept with an alarm, in characters.
const MAX_NOTE_CHARS: usize = 2000;
/// Woken turns in a row, with no message from the person between them, after which the session is not woken again
/// until they write: a day of hourly checks.
pub const MAX_WAKES_IN_A_ROW: u32 = 24;

/// How the news put in for the model starts, which tells it from what the person wrote when the history is shown
/// again: the alarm's note and the background commands' end.
const ALARM_NOTE: &str = "[The alarm you set ";
const ENDED_NOTE: &str = "[Background commands ended: ";

/// Whether a user message of the history is news the agent put in rather than something the person wrote.
pub(crate) fn is_news(text: &str) -> bool {
    text.starts_with(ALARM_NOTE)
        || text.starts_with(ENDED_NOTE)
        || text.starts_with(super::goal::GOAL_NOTE)
        || text.starts_with(super::guard::CHECK_NOTE)
        || text.starts_with(crate::subagent::BACKGROUND_NOTE)
}

/// The `_meta` of a `user_message_chunk` that holds news.
pub(crate) fn news_meta() -> Value {
    json!({"codezal": {"news": true}})
}

/// The answer when the client cannot start a turn on its own.
pub const CANNOT_WAKE: &str =
    "This client cannot start a turn on its own (it runs unattended or does not support \
it), so no alarm was set. To wait now, use bash_output with wait, or sleep in a command.";

/// The tool as the model sees it. Setting an alarm needs the session and its client, so the session runs it
/// ([`Session::run_schedule_wakeup`]); this describes it and gives its title.
pub struct ScheduleWakeupTool;

#[async_trait::async_trait]
impl Tool for ScheduleWakeupTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: format!(
                "Set an alarm that wakes you after your turn is over: when it goes off, a new turn starts with \
                 your note, as if the user sent it. Use it to check on something later (a deploy, a long job \
                 elsewhere, a page that changes) without the user asking. There is one alarm: setting another \
                 replaces it, and cancel takes it back. The wait is {MIN_DELAY_SECS} seconds to {} hours. You do \
                 not need one to hear that a background command ended: that wakes you already.",
                MAX_DELAY_SECS / 3600
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "delay": {"type": "number", "description": "Seconds from now until the alarm goes off"},
                    "note": {"type": "string", "description": "What to do when woken, given back to you then; say enough to pick the work up again"},
                    "cancel": {"type": "boolean", "description": "Take back the alarm set before instead (optional)"}
                }
            }),
        }
    }
    fn kind(&self) -> codezal_protocol::ToolKind {
        codezal_protocol::ToolKind::Other
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        if cancels(args) {
            return "Take back the alarm".into();
        }
        match args.get("delay").and_then(Value::as_f64) {
            Some(d) => format!("Wake up in {}", span(clamp(d))),
            None => "Set an alarm".into(),
        }
    }
    async fn run(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput::error("schedule_wakeup calls are run by the session")
    }
}

fn cancels(args: &Value) -> bool {
    args.get("cancel").and_then(Value::as_bool) == Some(true)
}

/// A delay in seconds as an alarm takes it.
fn clamp(secs: f64) -> Duration {
    let secs = if secs.is_finite() { secs } else { 0.0 };
    Duration::from_secs_f64(secs.clamp(MIN_DELAY_SECS as f64, MAX_DELAY_SECS as f64))
}

/// A duration as a person reads it: `45s`, `5m`, `2h 5m`.
pub(crate) fn span(d: Duration) -> String {
    let s = d.as_secs_f64().round() as u64;
    if s < 60 {
        return format!("{s}s");
    }
    let m = (s + 30) / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

struct Alarm {
    set: Instant,
    due: Instant,
    note: String,
}

/// What the model is told of an alarm that went off.
fn rung_note(a: &Alarm, now: Instant) -> String {
    format!(
        "{ALARM_NOTE}{} ago went off. Your note: {}]",
        span(now - a.set),
        a.note
    )
}

/// A session's alarm and what its waiter waits on.
#[derive(Default)]
pub(crate) struct Wake {
    alarm: StdMutex<Option<Alarm>>,
    /// Notes of alarms that went off and were replaced by a new one before the model was told.
    rung: StdMutex<Vec<String>>,
    /// Signalled when something the waiter looks at changes: the alarm was set or taken back, or a turn ended.
    poke: Arc<Notify>,
    /// Stops the waiter, when the session closes.
    closed: CancellationToken,
    /// Set once a waiter runs, so opening the session again does not start a second.
    watched: AtomicBool,
    /// Set when the person stops a turn and cleared by the next turn or by news that comes after: news from before
    /// the stop does not start a turn of its own.
    quiet: AtomicBool,
    /// Woken turns since the person last wrote; see [`MAX_WAKES_IN_A_ROW`].
    woken_in_row: AtomicU32,
}

impl Wake {
    /// Sets the alarm, and gives how far off the one it replaces was, if one was waiting.
    fn set(&self, delay: Duration, note: String) -> Option<Duration> {
        let now = Instant::now();
        let before = self.alarm.lock().ok().and_then(|mut a| {
            a.replace(Alarm {
                set: now,
                due: now + delay,
                note,
            })
        });
        self.poke.notify_one();
        match before {
            // One that went off and was not told yet is kept to be told, not replaced.
            Some(a) if a.due <= now => {
                if let Ok(mut rung) = self.rung.lock() {
                    rung.push(rung_note(&a, now));
                }
                None
            }
            before => before.map(|a| a.due - now),
        }
    }

    /// Takes the alarm back; false when there was none, or it went off already.
    pub(crate) fn cancel(&self) -> bool {
        let now = Instant::now();
        let taken = self
            .alarm
            .lock()
            .ok()
            .is_some_and(|mut a| a.take_if(|a| a.due > now).is_some());
        self.poke.notify_one();
        taken
    }

    /// The alarm while it waits: how long until it goes off, and its note.
    pub(crate) fn waiting(&self) -> Option<(Duration, String)> {
        let now = Instant::now();
        let a = self.alarm.lock().ok()?;
        a.as_ref()
            .filter(|a| a.due > now)
            .map(|a| (a.due - now, a.note.clone()))
    }

    fn due(&self) -> Option<Instant> {
        let now = Instant::now();
        let a = self.alarm.lock().ok()?;
        a.as_ref().map(|a| a.due).filter(|d| *d > now)
    }

    fn rang(&self) -> bool {
        let now = Instant::now();
        self.rung.lock().is_ok_and(|r| !r.is_empty())
            || self
                .alarm
                .lock()
                .is_ok_and(|a| a.as_ref().is_some_and(|a| a.due <= now))
    }

    /// The notes for the model of the alarms that went off, taking them.
    fn take_rung(&self) -> Option<String> {
        let now = Instant::now();
        let mut notes = self
            .rung
            .lock()
            .map(|mut r| std::mem::take(&mut *r))
            .unwrap_or_default();
        if let Some(a) = self
            .alarm
            .lock()
            .ok()
            .and_then(|mut a| a.take_if(|a| a.due <= now))
        {
            notes.push(rung_note(&a, now));
        }
        (!notes.is_empty()).then(|| notes.join("\n"))
    }

    /// Something the waiter looks at changed.
    pub(crate) fn poke(&self) {
        self.poke.notify_one();
    }

    /// Stops the waiter; the session is closing.
    pub(crate) fn close(&self) {
        self.closed.cancel();
    }

    /// The person stopped the running turn.
    pub(crate) fn hush(&self) {
        self.quiet.store(true, Ordering::Release);
    }

    /// A turn is starting, which takes any news itself.
    pub(crate) fn turn_began(&self) {
        self.quiet.store(false, Ordering::Release);
    }

    /// What stops work that lives as long as the session: it is cancelled when the session closes.
    pub(crate) fn closing(&self) -> CancellationToken {
        self.closed.child_token()
    }

    /// The person wrote: the session may be woken again.
    pub(crate) fn person_wrote(&self) {
        self.woken_in_row.store(0, Ordering::Release);
    }

    /// Whether the woken turns since the person last wrote reached the most there may be.
    fn worn_out(&self) -> bool {
        self.woken_in_row.load(Ordering::Acquire) >= MAX_WAKES_IN_A_ROW
    }
}

/// What the model is told when background commands ended, one line each.
fn ended_note(lines: &[String]) -> String {
    format!(
        "{ENDED_NOTE}{}. Read what they wrote last with bash_output.]",
        lines.join("; ")
    )
}

impl Session {
    /// Runs a `schedule_wakeup` call that [`Session::prepare`] let through.
    pub(crate) fn run_schedule_wakeup(&self, client: &Arc<dyn Client>, args: &Value) -> ToolOutput {
        if cancels(args) {
            return ToolOutput::ok(if self.wake.cancel() {
                "The alarm is taken back."
            } else {
                "There was no alarm waiting."
            });
        }
        if !client.wakes() {
            return ToolOutput::error(CANNOT_WAKE);
        }
        if self.wake.worn_out() {
            return ToolOutput::error(format!(
                "You were woken {MAX_WAKES_IN_A_ROW} times in a row without the user writing, the most there may \
                 be, so no alarm was set. Say what is left for the user to decide."
            ));
        }
        let Some(asked) = args.get("delay").and_then(Value::as_f64) else {
            return ToolOutput::error(format!(
                "`delay` is missing: give the seconds until the alarm, {MIN_DELAY_SECS} to {MAX_DELAY_SECS}"
            ));
        };
        let note = args
            .get("note")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if note.is_empty() {
            return ToolOutput::error(
                "`note` is missing: say what to do when woken; it is all you are given then",
            );
        }
        let note: String = note.chars().take(MAX_NOTE_CHARS).collect();
        let delay = clamp(asked);
        let replaced = self.wake.set(delay, note);
        let now = chrono::Local::now();
        let at = now + delay;
        let clock = if at.date_naive() == now.date_naive() {
            at.format("%H:%M")
        } else {
            at.format("%Y-%m-%d %H:%M")
        };
        let mut out = format!(
            "Alarm set for {} from now (about {clock}). When it goes off and your turn is over, a new turn starts \
             with your note; if a turn is running then, the note comes in it.",
            span(delay),
        );
        if (asked - delay.as_secs_f64()).abs() >= 1.0 {
            out.push_str(&format!(
                " The wait asked was outside {MIN_DELAY_SECS} to {MAX_DELAY_SECS} seconds and was brought into it."
            ));
        }
        if let Some(left) = replaced {
            out.push_str(&format!(
                " It replaces the alarm that was to go off in {}.",
                span(left)
            ));
        }
        ToolOutput::ok(out)
    }

    /// Whether there is news the model has not heard: the alarm went off, a background command ended on its own,
    /// or a background subagent finished.
    pub(crate) fn has_news(&self) -> bool {
        self.wake.rang() || self.jobs.has_news() || self.background.has_news()
    }

    /// The news for the model, taken so it is told once: the alarm that went off, the background commands that
    /// ended, stopped ones included, and the answers of background subagents.
    pub(crate) fn take_news(&self) -> Option<String> {
        let mut notes = Vec::new();
        notes.extend(self.wake.take_rung());
        let ended = self.jobs.take_ended();
        if !ended.is_empty() {
            notes.push(ended_note(&ended));
        }
        notes.extend(self.background.take());
        (!notes.is_empty()).then(|| notes.join("\n"))
    }

    /// Starts the waiter that tells `client` when the session is idle and has news; once per session, and not for a
    /// subagent's, whose turns its parent runs, or for a client that does not wake.
    pub(crate) fn watch(self: &Arc<Self>, client: Arc<dyn Client>) {
        if self.parent.is_some()
            || !client.wakes()
            || self.wake.watched.swap(true, Ordering::AcqRel)
        {
            return;
        }
        // The waiter holds the session weakly and its signals by handles of their own, so it keeps neither the
        // session nor its commands alive.
        let session = Arc::downgrade(self);
        let poke = self.wake.poke.clone();
        let ended = self.jobs.news();
        let answered = self.background.news();
        let closed = self.wake.closed.clone();
        let id = self.id.clone();
        let mut due = self.wake.due();
        tokio::spawn(async move {
            loop {
                // A day past any alarm when there is none: the branch is off then, but takes a time all the same.
                let until =
                    due.unwrap_or_else(|| Instant::now() + Duration::from_secs(MAX_DELAY_SECS * 2));
                // Whether news came now, rather than something else changing.
                let fresh = tokio::select! {
                    _ = closed.cancelled() => break,
                    _ = poke.notified() => false,
                    _ = ended.notified() => true,
                    _ = answered.notified() => true,
                    _ = tokio::time::sleep_until(until), if due.is_some() => true,
                };
                let Some(s) = session.upgrade() else { break };
                if fresh {
                    s.wake.quiet.store(false, Ordering::Release);
                }
                due = s.wake.due();
                if !s.is_running()
                    && !s.wake.quiet.load(Ordering::Acquire)
                    && !s.wake.worn_out()
                    && s.has_news()
                {
                    client.wakeup(&id);
                }
            }
        });
    }

    /// Runs a turn for the session's news, reserved with [`Session::begin_turn`]. The news goes in as a message, shown
    /// to the client as a user message marked as news, after the `beforePrompt` hooks, which may refuse it as they
    /// refuse a person's message. With none left (a turn took it meanwhile) the turn ends at once and says so in
    /// `_meta.codezal.woke: false`, for the client to pass over it.
    pub async fn run_wake(
        self: &Arc<Self>,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        start: TurnStart,
    ) -> Result<PromptResponse, RpcError> {
        let TurnStart { cancel, mut rx } = start;
        let turn = EndTurn(self);
        let result = match self.take_news() {
            None => Ok(PromptResponse {
                stop_reason: StopReason::EndTurn,
                usage: None,
                meta: Some(json!({"codezal": {"woke": false}})),
            }),
            Some(mut note) => {
                let woken = self.wake.woken_in_row.fetch_add(1, Ordering::AcqRel) + 1;
                if woken >= MAX_WAKES_IN_A_ROW {
                    note.push_str(&format!(
                        "\n[You have been woken {woken} times in a row without the user writing; you will not be \
                         woken again until they do.]"
                    ));
                }
                let mut parts = vec![Part::Text { text: note.clone() }];
                match self.before_prompt(eng, &mut parts, &cancel).await {
                    Err(e) => Err(e),
                    Ok(()) => {
                        self.notify(
                            client,
                            SessionUpdate::UserMessageChunk {
                                content: ContentBlock::text(note),
                                message_id: None,
                                meta: Some(news_meta()),
                            },
                        );
                        self.run_turn(eng, client, parts, &cancel, &mut rx).await
                    }
                }
            }
        };
        drop(turn);
        rx.close();
        while rx.try_recv().is_ok() {}
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codezal_protocol::{
        RequestPermissionRequest, RequestPermissionResponse, SessionNotification,
    };

    /// A client that keeps the sessions it was told to wake.
    struct Woken {
        wakes: bool,
        woke: StdMutex<Vec<String>>,
    }

    impl Woken {
        fn new(wakes: bool) -> Arc<Woken> {
            Arc::new(Woken {
                wakes,
                woke: StdMutex::new(Vec::new()),
            })
        }
        fn woke(&self) -> Vec<String> {
            self.woke.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl Client for Woken {
        fn notify(&self, _n: SessionNotification) {}
        async fn request_permission(
            &self,
            _req: RequestPermissionRequest,
        ) -> Result<RequestPermissionResponse, RpcError> {
            Err(RpcError::internal("not asked here"))
        }
        fn wakes(&self) -> bool {
            self.wakes
        }
        fn wakeup(&self, session_id: &str) {
            self.woke.lock().unwrap().push(session_id.into());
        }
    }

    fn session() -> Arc<Session> {
        Arc::new(Session::new(
            "s".into(),
            std::env::temp_dir(),
            Vec::new(),
            None,
            String::new(),
        ))
    }

    /// Lets the waiter run what is ready, time standing still.
    async fn settle() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_session_is_woken_when_its_alarm_goes_off() {
        let (s, c) = (session(), Woken::new(true));
        s.watch(c.clone());
        let client: Arc<dyn Client> = c.clone();
        let out =
            s.run_schedule_wakeup(&client, &json!({"delay": 60, "note": "look at the deploy"}));
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.contains("1m from now"), "{}", out.text);
        tokio::time::sleep(Duration::from_secs(59)).await;
        settle().await;
        assert!(c.woke().is_empty(), "not before it goes off");
        tokio::time::sleep(Duration::from_secs(2)).await;
        settle().await;
        assert_eq!(c.woke(), ["s"]);
        let news = s.take_news().unwrap();
        assert!(news.contains("look at the deploy"), "{news}");
        assert!(!s.has_news());
    }

    #[tokio::test(start_paused = true)]
    async fn an_alarm_during_a_turn_wakes_the_session_when_the_turn_ends() {
        let (s, c) = (session(), Woken::new(true));
        s.watch(c.clone());
        let client: Arc<dyn Client> = c.clone();
        let _turn = s.begin_turn().unwrap();
        s.run_schedule_wakeup(&client, &json!({"delay": 30, "note": "n"}));
        tokio::time::sleep(Duration::from_secs(31)).await;
        settle().await;
        assert!(c.woke().is_empty(), "a running turn takes the news itself");
        s.end_turn();
        settle().await;
        assert_eq!(c.woke(), ["s"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stopped_turn_is_not_followed_by_one_for_news_from_before_the_stop() {
        let (s, c) = (session(), Woken::new(true));
        s.watch(c.clone());
        let client: Arc<dyn Client> = c.clone();
        let _turn = s.begin_turn().unwrap();
        s.run_schedule_wakeup(&client, &json!({"delay": 30, "note": "first"}));
        tokio::time::sleep(Duration::from_secs(31)).await;
        settle().await;
        s.cancel();
        s.end_turn();
        settle().await;
        assert!(c.woke().is_empty(), "the person stopped the agent");
        assert!(s.has_news(), "the news waits for their next message");
        // News that comes after the stop wakes it again, and the first alarm is told with it.
        assert_eq!(s.wake.set(Duration::from_secs(30), "second".into()), None);
        tokio::time::sleep(Duration::from_secs(31)).await;
        settle().await;
        assert_eq!(c.woke(), ["s"]);
        let news = s.take_news().unwrap();
        assert!(news.contains("first") && news.contains("second"), "{news}");
    }

    #[tokio::test(start_paused = true)]
    async fn after_the_most_woken_turns_in_a_row_only_the_person_wakes_it_again() {
        let (s, c) = (session(), Woken::new(true));
        s.watch(c.clone());
        let client: Arc<dyn Client> = c.clone();
        s.wake
            .woken_in_row
            .store(MAX_WAKES_IN_A_ROW, Ordering::Release);
        let out = s.run_schedule_wakeup(&client, &json!({"delay": 60, "note": "n"}));
        assert!(
            out.is_error && out.text.contains("in a row"),
            "{}",
            out.text
        );
        s.wake.set(Duration::from_secs(30), "n".into());
        tokio::time::sleep(Duration::from_secs(31)).await;
        settle().await;
        assert!(c.woke().is_empty());
        s.wake.person_wrote();
        let out = s.run_schedule_wakeup(&client, &json!({"delay": 60, "note": "n"}));
        assert!(!out.is_error, "{}", out.text);
    }

    #[tokio::test]
    async fn a_wake_with_no_news_left_does_nothing_and_says_so() {
        let home = tempfile::tempdir().unwrap();
        let eng = Engine::new(crate::Config::for_tests(home.path()), None).unwrap();
        let (s, c) = (session(), Woken::new(true));
        let client: Arc<dyn Client> = c;
        let start = s.begin_turn().unwrap();
        let r = s.run_wake(&eng, &client, start).await.unwrap();
        assert_eq!(r.meta, Some(json!({"codezal": {"woke": false}})));
        assert!(s.state.lock().await.items.is_empty());
        assert!(!s.is_running());
    }

    #[test]
    fn news_is_told_from_what_the_person_wrote() {
        assert!(is_news(&ended_note(&["bg1 `x` exited with code 0".into()])));
        assert!(is_news("[The alarm you set 5m ago went off. Your note: n]"));
        assert!(!is_news("the alarm you set"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_does_not_wake_gets_no_alarm_and_no_waiter() {
        let (s, c) = (session(), Woken::new(false));
        s.watch(c.clone());
        assert!(!s.wake.watched.load(Ordering::Acquire));
        let client: Arc<dyn Client> = c.clone();
        let out = s.run_schedule_wakeup(&client, &json!({"delay": 60, "note": "n"}));
        assert!(out.is_error && out.text == CANNOT_WAKE);
        assert!(s.wake.waiting().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_without_a_note_or_delay_sets_nothing_and_says_what_is_missing() {
        let s = session();
        let client: Arc<dyn Client> = Woken::new(true);
        let out = s.run_schedule_wakeup(&client, &json!({"delay": 60}));
        assert!(out.is_error && out.text.contains("`note`"));
        let out = s.run_schedule_wakeup(&client, &json!({"note": "n"}));
        assert!(out.is_error && out.text.contains("`delay`"));
        let out = s.run_schedule_wakeup(&client, &json!({"delay": 5, "note": "n"}));
        assert!(out.text.contains("brought into it"), "{}", out.text);
        let out = s.run_schedule_wakeup(&client, &json!({"cancel": true}));
        assert_eq!(out.text, "The alarm is taken back.");
    }

    #[test]
    fn spans_read_as_a_person_says_them() {
        assert_eq!(span(Duration::from_secs(45)), "45s");
        assert_eq!(span(Duration::from_secs(300)), "5m");
        assert_eq!(span(Duration::from_secs(3600)), "1h");
        assert_eq!(span(Duration::from_secs(7500)), "2h 5m");
        assert_eq!(span(Duration::from_secs(3599)), "1h");
    }

    #[test]
    fn a_delay_is_brought_into_its_range() {
        assert_eq!(clamp(5.0), Duration::from_secs(MIN_DELAY_SECS));
        assert_eq!(clamp(1e9), Duration::from_secs(MAX_DELAY_SECS));
        assert_eq!(clamp(f64::NAN), Duration::from_secs(MIN_DELAY_SECS));
        assert_eq!(clamp(90.0), Duration::from_secs(90));
    }

    #[tokio::test(start_paused = true)]
    async fn an_alarm_rings_once_and_is_taken_with_its_note() {
        let w = Wake::default();
        assert!(w
            .set(Duration::from_secs(60), "check the deploy".into())
            .is_none());
        assert!(!w.rang());
        assert_eq!(
            w.waiting().map(|(_, n)| n).as_deref(),
            Some("check the deploy")
        );
        assert!(w.take_rung().is_none(), "not before it goes off");
        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(w.rang());
        assert!(w.waiting().is_none());
        assert!(w.due().is_none(), "a rung alarm is not waited on again");
        let note = w.take_rung().unwrap();
        assert!(
            note.contains("1m ago") && note.contains("check the deploy"),
            "{note}"
        );
        assert!(!w.rang() && w.take_rung().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_alarm_replaces_the_one_before_and_cancel_takes_it_back() {
        let w = Wake::default();
        w.set(Duration::from_secs(600), "a".into());
        let left = w.set(Duration::from_secs(60), "b".into());
        assert_eq!(left, Some(Duration::from_secs(600)));
        assert_eq!(w.waiting().map(|(_, n)| n).as_deref(), Some("b"));
        assert!(w.cancel());
        assert!(!w.cancel());
        assert!(w.waiting().is_none());
    }
}
