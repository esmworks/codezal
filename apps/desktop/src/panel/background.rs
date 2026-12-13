//! What the open session runs beside its turn: the commands its `bash` left in the background, the subagents it
//! started, and the alarm the model set. The agent lists the commands only when asked, so the tab asks every two
//! seconds while it shows; the subagents are known from the session's own updates.

use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use codezal_protocol::{Alarm, ContentBlock, Job, JobsResult, SessionUpdate, ToolCallStatus};
use rune::{El, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::host::Host;
use crate::{icons, words};

/// How often the list of commands is asked for while the tab shows.
const EVERY: f64 = 2.0;
/// How often it is asked for while the tab is hidden, for the composer's count: during a turn, which may start
/// one, and while one runs.
const HIDDEN_EVERY: f64 = 5.0;
/// How much of a command's output the tab reads: its end.
const TAIL: u64 = 64 * 1024;

/// A subagent, from the `subagent` call that runs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Sub {
    pub call: String,
    pub title: String,
    pub status: ToolCallStatus,
    /// The subagent's own session, once it has one: its work is read from there.
    pub session: Option<String>,
    /// Its tool calls as they come: id, title, how they stand.
    pub calls: Vec<(String, String, ToolCallStatus)>,
}

impl Sub {
    fn runs(&self) -> bool {
        matches!(
            self.status,
            ToolCallStatus::Pending | ToolCallStatus::InProgress
        )
    }
}

/// One step of a subagent's work, as its history tells it.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Said(String),
    Called(String, ToolCallStatus),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Open {
    Job(String),
    Sub(String),
    /// A command the turn waits on, by its call (see [`super::shell`]).
    Shell(String),
}

#[derive(Default)]
pub struct Background {
    /// The session the lists belong to.
    session: Option<String>,
    pub jobs: Vec<Job>,
    /// When the agent last listed the commands, which is when their times were counted.
    pub listed: Option<Instant>,
    pub alarm: Option<Alarm>,
    pub subs: Vec<Sub>,
    pub open: Option<Open>,
    /// The clock when the commands were last asked for, and whether the answer is still out.
    asked: Option<f64>,
    waiting: bool,
    /// The open command's output: its id, the agent's byte count when it was read, and its end.
    output: Option<(String, u64, String)>,
    /// The open subagent's work, by its call.
    history: Option<(String, Vec<Step>)>,
    pub error: Option<String>,
    /// A turn ran at the last tick: the list is asked for once more when it ends, for what it left running.
    was_live: bool,
    /// The commands are another agent's, which has no way to stop one.
    foreign: bool,
}

impl Background {
    /// Forgets what belonged to another session.
    fn follow(&mut self, session: Option<&str>) {
        if self.session.as_deref() != session {
            *self = Background {
                session: session.map(str::to_owned),
                ..Background::default()
            };
        }
    }

    /// Takes in one update of the open session: a `subagent` call, or a call one of them made.
    pub fn note(&mut self, session: &str, update: &SessionUpdate) {
        self.follow(Some(session));
        match update {
            SessionUpdate::ToolCall(c) => {
                let (sub, child_session) = subagent_meta(c.meta.as_ref());
                if sub {
                    self.subs.retain(|s| s.call != c.tool_call_id);
                    self.subs.push(Sub {
                        call: c.tool_call_id.clone(),
                        title: c.title.clone(),
                        status: c.status.unwrap_or(ToolCallStatus::Pending),
                        session: child_session,
                        calls: Vec::new(),
                    });
                } else if let Some(parent) = parent_call(c.meta.as_ref())
                    && let Some(s) = self.subs.iter_mut().find(|s| s.call == parent)
                {
                    s.calls.push((
                        c.tool_call_id.clone(),
                        c.title.clone(),
                        c.status.unwrap_or(ToolCallStatus::Pending),
                    ));
                }
            }
            SessionUpdate::ToolCallUpdate(u) => {
                if let Some(s) = self.subs.iter_mut().find(|s| s.call == u.tool_call_id) {
                    if let Some(t) = &u.title {
                        s.title = t.clone();
                    }
                    if let Some(st) = u.status {
                        s.status = st;
                    }
                    if let (_, Some(id)) = subagent_meta(u.meta.as_ref()) {
                        s.session = Some(id);
                    }
                    return;
                }
                for s in &mut self.subs {
                    if let Some(c) = s.calls.iter_mut().find(|c| c.0 == u.tool_call_id) {
                        if let Some(t) = &u.title {
                            c.1 = t.clone();
                        }
                        if let Some(st) = u.status {
                            c.2 = st;
                        }
                        return;
                    }
                }
            }
            _ => {}
        }
    }

    /// The agent's list of commands for `session`.
    pub fn jobs_in(&mut self, session: &str, r: Result<JobsResult, String>) {
        if self.session.as_deref() != Some(session) {
            return;
        }
        self.waiting = false;
        match r {
            Ok(r) => {
                self.jobs = r.jobs;
                self.listed = Some(Instant::now());
                self.alarm = r.alarm;
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// A subagent's work, read from its session.
    pub fn history_in(&mut self, session: &str, call: &str, updates: Vec<SessionUpdate>) {
        if self.session.as_deref() != Some(session) {
            return;
        }
        self.history = Some((call.to_owned(), steps(&updates)));
    }

    fn running(&self) -> impl Iterator<Item = Item<'_>> {
        let jobs = self
            .jobs
            .iter()
            .filter(|j| j.ended.is_none())
            .map(Item::Job);
        let subs = self.subs.iter().rev().filter(|s| s.runs()).map(Item::Sub);
        subs.chain(jobs)
    }

    fn finished(&self) -> impl Iterator<Item = Item<'_>> {
        let jobs = self
            .jobs
            .iter()
            .rev()
            .filter(|j| j.ended.is_some())
            .map(Item::Job);
        let subs = self.subs.iter().rev().filter(|s| !s.runs()).map(Item::Sub);
        subs.chain(jobs)
    }

    /// Asks for the commands at the next tick rather than when two seconds are up.
    pub fn ask_now(&mut self) {
        self.asked = None;
    }

    /// Reads the open command's output again when the agent counts more than was read; the mark is its count, not
    /// the file's length, which runs ahead of it while the command writes. True when it was read.
    fn read_open(&mut self) -> bool {
        let Some(Open::Job(id)) = &self.open else {
            return false;
        };
        let Some(job) = self.jobs.iter().find(|j| &j.id == id) else {
            return false;
        };
        let read = self.output.as_ref().filter(|o| &o.0 == id).map(|o| o.1);
        if read == Some(job.bytes) {
            return false;
        }
        let Some((_, out)) = tail(&job.path) else {
            return false;
        };
        self.output = Some((id.clone(), job.bytes, out));
        true
    }

    /// How many things run now, for the tab's badge.
    pub fn busy(&self) -> usize {
        self.running().count()
    }
}

enum Item<'a> {
    Job(&'a Job),
    Sub(&'a Sub),
}

/// Whether a call's `_meta` marks it as a `subagent` call, and the session it names for it.
fn subagent_meta(meta: Option<&Value>) -> (bool, Option<String>) {
    let Some(m) = meta.and_then(|m| m.get("codezal")) else {
        return (false, None);
    };
    let session = m
        .get("subagentSessionId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    (
        m.get("subagent").and_then(Value::as_bool) == Some(true),
        session,
    )
}

/// The `subagent` call a subagent's own call belongs to.
fn parent_call(meta: Option<&Value>) -> Option<String> {
    meta?
        .pointer("/codezal/parentToolCallId")?
        .as_str()
        .map(str::to_owned)
}

fn block_text(b: &ContentBlock) -> String {
    match b {
        ContentBlock::Text { text } => text.clone(),
        _ => String::new(),
    }
}

/// A subagent's history as what it said and what it called, in order; consecutive chunks of what it said join.
pub fn steps(updates: &[SessionUpdate]) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    for u in updates {
        match u {
            SessionUpdate::AgentMessageChunk { content, .. } => {
                let t = block_text(content);
                match out.last_mut() {
                    Some(Step::Said(s)) => s.push_str(&t),
                    _ => out.push(Step::Said(t)),
                }
            }
            SessionUpdate::ToolCall(c) => out.push(Step::Called(
                c.title.clone(),
                c.status.unwrap_or(ToolCallStatus::Pending),
            )),
            SessionUpdate::ToolCallUpdate(u) => {
                // A call's end updates the step it opened; the history names each call once.
                if let Some(st) = u.status
                    && let Some(Step::Called(_, s)) =
                        out.iter_mut().rev().find(|s| matches!(s, Step::Called(..)))
                {
                    *s = st;
                }
            }
            _ => {}
        }
    }
    out.retain(|s| !matches!(s, Step::Said(t) if t.trim().is_empty()));
    out
}

/// The end of the file at `path`, from `TAIL` bytes before it; the first line, cut in the middle, is dropped.
fn tail(path: &str) -> Option<(u64, String)> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(TAIL);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    f.take(TAIL).read_to_end(&mut bytes).ok()?;
    let mut s = String::from_utf8_lossy(&bytes).into_owned();
    if from > 0
        && let Some(i) = s.find('\n')
    {
        s.drain(..=i);
    }
    Some((len, s))
}

/// Keeps the tab current while it shows: asks for the commands every two seconds, reads the open command's
/// output when it grew, and the open subagent's work while it runs. True when anything changed.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    let shows = s.panel.open && s.panel.active == Some(super::Tab::Background);
    if s.foreign() {
        return other(s, tx, shows);
    }
    let session = s.session.clone();
    let live = s.live;
    let b = &mut s.panel.background;
    b.follow(session.as_deref());
    let Some(session) = session else { return false };
    let ended = std::mem::replace(&mut b.was_live, live) && !live;
    if ended {
        b.ask_now();
    }
    if !shows && !live && !ended && b.busy() == 0 && b.asked.is_some() {
        return false;
    }
    let every = if shows { EVERY } else { HIDDEN_EVERY };
    let mut changed = false;
    let clock = s.clock;
    let due = b.asked.is_none_or(|t| clock - t >= every);
    if due && !b.waiting {
        b.asked = Some(clock);
        b.waiting = true;
        s.ask(Ask::Jobs {
            session: session.clone(),
        });
        let b = &s.panel.background;
        let history = match &b.open {
            Some(Open::Sub(call)) => b
                .subs
                .iter()
                .find(|x| &x.call == call)
                .filter(|sub| sub.runs() || b.history.as_ref().is_none_or(|h| &h.0 != call))
                .and_then(|sub| Some((sub.session.clone()?, call.clone()))),
            _ => None,
        };
        if let Some((sub, call)) = history {
            s.ask(Ask::History {
                session: session.clone(),
                sub,
                call,
            });
        }
    }
    let b = &mut s.panel.background;
    changed |= b.read_open();
    let left = b.asked.map_or(0.0, |t| (t + every - clock).max(0.05));
    tx.wake_after(Duration::from_secs_f64(left));
    changed
}

/// Keeps the list of another agent's commands current. It is not asked: what it left running is known from its
/// updates (see [`crate::detached`]), and the list is made again from them as often as Codezal's agent is asked.
fn other(s: &mut Host, tx: &mut Tx, shows: bool) -> bool {
    let session = s.session.clone();
    let jobs = session
        .as_deref()
        .map(|id| s.detached.jobs(id))
        .unwrap_or_default();
    let clock = s.clock;
    let b = &mut s.panel.background;
    b.follow(session.as_deref());
    b.foreign = true;
    if jobs.is_empty() && b.jobs.is_empty() {
        return false;
    }
    let shape = |v: &[Job]| -> Vec<(String, bool)> {
        v.iter()
            .map(|j| (j.id.clone(), j.ended.is_some()))
            .collect()
    };
    let every = if shows { EVERY } else { HIDDEN_EVERY };
    let due = b.asked.is_none_or(|t| clock - t >= every);
    let mut changed = false;
    // A command that began or ended shows at once; the times and sizes move at the usual pace.
    if due || shape(&jobs) != shape(&b.jobs) {
        b.jobs = jobs;
        b.listed = Some(Instant::now());
        b.asked = Some(clock);
        changed = true;
    }
    changed |= b.read_open();
    if b.busy() > 0 || shows {
        let left = b.asked.map_or(0.0, |t| (t + every - clock).max(0.05));
        tx.wake_after(Duration::from_secs_f64(left));
    }
    changed
}

/// How many things the composer's count shows.
fn counted(s: &Host) -> Option<usize> {
    let n = s.panel.background.busy();
    let shows = s.panel.open && s.panel.active == Some(super::Tab::Background);
    (n > 0 && !shows).then_some(n)
}

/// The composer's count of what runs in the background, which opens the tab that lists it; none while nothing
/// runs or the tab already shows.
pub fn chip(s: &Host, p: &Pal) -> Option<El> {
    let n = counted(s)?;
    let label = words::running_in_background(n);
    Some(
        row()
            .key("composer-background")
            .h(28.0)
            .px(8.0)
            .gap(6.0)
            .radius(7.0)
            .center_y()
            .hover(p.hover)
            .role("button")
            .label(label.clone())
            .child(icon(&icons::LIST, 14.0).color(p.muted))
            .child(
                text(label)
                    .font(style(13.0, 400.0))
                    .color(p.muted)
                    .truncate()
                    .min_w(0.0),
            )
            .on_press(|s: &mut Host| {
                let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
                s.panel.show(super::Tab::Background, &cwd, wake.as_ref());
            }),
    )
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

fn small_button(p: &Pal, key: impl Into<String>, label: &str, color: rune::Color) -> El {
    row()
        .key(key)
        .h(24.0)
        .px(8.0)
        .radius(6.0)
        .center_y()
        .hover(p.hover)
        .child(text(label.to_owned()).font(style(12.0, 500.0)).color(color))
}

fn stop_job(p: &Pal, id: &str) -> El {
    let id = id.to_owned();
    small_button(p, format!("stop-job-{id}"), words::stop(), p.danger).on_press_tx(
        move |s: &mut Host, tx: &mut Tx| {
            if let Some(session) = s.session.clone() {
                s.ask(Ask::StopJob {
                    session,
                    id: id.clone(),
                });
                s.panel.background.asked = None;
            }
            tx.instant();
        },
    )
}

fn stop_sub(p: &Pal, call: &str) -> El {
    let call = call.to_owned();
    small_button(p, format!("stop-sub-{call}"), words::stop(), p.danger).on_press_tx(
        move |s: &mut Host, tx: &mut Tx| {
            if let Some(session) = s.session.clone() {
                s.ask(Ask::StopSubagent {
                    session,
                    call: call.clone(),
                });
            }
            tx.instant();
        },
    )
}

fn dot(p: &Pal, live: bool, failed: bool) -> El {
    let c = if failed {
        p.danger
    } else if live {
        p.warning
    } else {
        p.success
    };
    el().size(7.0, 7.0).radius(4.0).fill(c)
}

/// Whether a command's end, as the agent words it, is a failure. Another agent says no exit code, and its
/// commands end as done.
fn failed(how: &str) -> bool {
    how != words::done() && !how.contains("code 0")
}

fn job_detail(j: &Job) -> String {
    let time = words::duration(j.seconds);
    let size = words::bytes(j.bytes);
    match &j.ended {
        Some(how) => format!("{} · {how} · {time} · {size}", j.id),
        None => format!("{} · {time} · {size}", j.id),
    }
}

fn sub_detail(sub: &Sub) -> String {
    let state = match sub.status {
        ToolCallStatus::Pending => words::waiting(),
        ToolCallStatus::InProgress => words::working(),
        ToolCallStatus::Completed => words::done(),
        ToolCallStatus::Failed => words::failed(),
    };
    format!("{state} · {}", words::calls(sub.calls.len()))
}

/// A line of the list; `stops` when its command can be stopped from here.
fn card(p: &Pal, item: &Item<'_>, stops: bool) -> El {
    let (key, glyph, title, detail, live, failed, open, stop) = match item {
        Item::Job(j) => (
            format!("job-{}", j.id),
            &icons::TERMINAL,
            super::shell::first_line(&j.command),
            job_detail(j),
            j.ended.is_none(),
            j.ended.as_deref().is_some_and(failed),
            Open::Job(j.id.clone()),
            (stops && j.ended.is_none()).then(|| stop_job(p, &j.id)),
        ),
        Item::Sub(sub) => (
            format!("sub-{}", sub.call),
            &icons::BOT,
            sub.title.clone(),
            sub_detail(sub),
            sub.runs(),
            sub.status == ToolCallStatus::Failed,
            Open::Sub(sub.call.clone()),
            sub.runs().then(|| stop_sub(p, &sub.call)),
        ),
    };
    let mono = matches!(item, Item::Job(_));
    let title_style = if mono {
        style(12.0, 400.0).mono()
    } else {
        style(12.5, 500.0)
    };
    let mut head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(glyph, 14.0).color(p.muted))
        .child(
            text(title)
                .font(title_style)
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some(stop) = stop {
        head = head.child(stop);
    }
    col()
        .key(key)
        .w_full()
        .padding(10.0)
        .gap(6.0)
        .radius(10.0)
        .fill(p.layer1)
        .border(1.0, p.border_muted)
        .hover(p.hover)
        .child(head)
        .child(
            row().gap(6.0).center_y().child(dot(p, live, failed)).child(
                text(detail)
                    .font(style(11.5, 400.0))
                    .color(p.muted)
                    .truncate(),
            ),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            s.panel.background.open = Some(open.clone());
            s.panel.background.asked = None;
            tx.instant();
        })
}

fn section(p: &Pal, key: &str, label: &str, items: Vec<El>) -> Option<El> {
    if items.is_empty() {
        return None;
    }
    Some(
        col()
            .key(key.to_owned())
            .w_full()
            .gap(6.0)
            .child(
                text(label.to_owned())
                    .font(style(11.5, 500.0))
                    .color(p.faint)
                    .px(2.0),
            )
            .children(items),
    )
}

fn alarm(p: &Pal, a: &Alarm) -> El {
    row()
        .key("alarm")
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .radius(10.0)
        .center_y()
        .fill(p.layer1)
        .border(1.0, p.border_muted)
        .child(icon(&icons::ALARM, 14.0).color(p.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(words::alarm_in(a.seconds))
                        .font(style(12.5, 500.0))
                        .color(p.text),
                )
                .child(
                    text(a.note.clone())
                        .font(style(11.5, 400.0))
                        .color(p.muted)
                        .truncate(),
                ),
        )
        .child(
            small_button(p, "cancel-alarm", words::cancel(), p.muted).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    if let Some(session) = s.session.clone() {
                        s.ask(Ask::CancelAlarm { session });
                        s.panel.background.alarm = None;
                        s.panel.background.asked = None;
                    }
                    tx.instant();
                },
            ),
        )
}

fn list(s: &Host, p: &Pal) -> El {
    let b = &s.panel.background;
    let running: Vec<El> = b.running().map(|i| card(p, &i, !b.foreign)).collect();
    let finished: Vec<El> = b.finished().map(|i| card(p, &i, !b.foreign)).collect();
    let mut body = col()
        .key("background-list")
        .w_full()
        .padding(10.0)
        .gap(14.0);
    if let Some(a) = &b.alarm {
        body = body.child(alarm(p, a));
    }
    if running.is_empty() && finished.is_empty() && b.alarm.is_none() {
        let note = if s.session.is_none() {
            words::no_chat_yet()
        } else {
            words::nothing_background()
        };
        return el()
            .key("background-empty")
            .w_full()
            .grow(1.0)
            .center()
            .padding(24.0)
            .child(
                text(note)
                    .font(style(12.5, 400.0))
                    .color(p.muted)
                    .align(rune::Align::Center),
            );
    }
    if let Some(sec) = section(p, "running", words::running(), running) {
        body = body.child(sec);
    }
    if let Some(sec) = section(p, "finished", words::finished(), finished) {
        body = body.child(sec);
    }
    if let Some(e) = &b.error {
        body = body.child(text(e.clone()).font(style(11.5, 400.0)).color(p.danger));
    }
    el().key("background-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(body)
}

pub(super) fn detail_head(p: &Pal, title: String, mono: bool, stop: Option<El>) -> El {
    let title_style = if mono {
        style(12.0, 500.0).mono()
    } else {
        style(13.0, 500.0)
    };
    let mut head = row()
        .key("background-head")
        .w_full()
        .h(40.0)
        .px(6.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .child(
            el().key("background-back")
                .size(28.0, 28.0)
                .radius(7.0)
                .center()
                .hover(p.hover)
                .label(words::back())
                .child(icon(&icons::ARROW_LEFT, 14.0).color(p.muted))
                .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                    let b = &mut s.panel.background;
                    b.open = None;
                    b.output = None;
                    tx.instant();
                }),
        )
        .child(
            text(title)
                .font(title_style)
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some(stop) = stop {
        head = head.child(stop);
    }
    head
}

fn job_view(s: &Host, p: &Pal, j: &Job) -> El {
    let b = &s.panel.background;
    let out = b
        .output
        .as_ref()
        .filter(|o| o.0 == j.id)
        .map(|o| o.2.as_str())
        .unwrap_or("");
    let body: El = if out.is_empty() {
        text(words::no_output())
            .font(style(12.0, 400.0))
            .color(p.faint)
    } else {
        text(out.to_owned())
            .font(style(11.5, 400.0).mono())
            .color(p.text)
            .selectable(true)
    };
    col()
        .key(format!("job-view-{}", j.id))
        .w_full()
        .h_full()
        .child(detail_head(
            p,
            super::shell::first_line(&j.command),
            true,
            (!b.foreign && j.ended.is_none()).then(|| stop_job(p, &j.id)),
        ))
        .child(
            text(job_detail(j))
                .font(style(11.5, 400.0))
                .color(p.muted)
                .px(12.0)
                .py(8.0),
        )
        .child(
            el().key("job-output")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .fill(p.bg_deep)
                .scroll(ScrollSpec::stick_bottom())
                .child(el().w_full().padding(12.0).child(body)),
        )
}

fn sub_view(s: &Host, p: &Pal, sub: &Sub) -> El {
    let b = &s.panel.background;
    let steps: &[Step] = match &b.history {
        Some((call, steps)) if call == &sub.call => steps,
        _ => &[],
    };
    let mut body = col().w_full().padding(12.0).gap(8.0);
    if steps.is_empty() {
        // Before its history comes, or with no session yet: its calls as they were seen.
        for (_, title, st) in &sub.calls {
            body = body.child(step_row(p, title, *st));
        }
        if sub.calls.is_empty() {
            let note = if sub.session.is_some() {
                words::loading()
            } else {
                words::waiting()
            };
            body = body.child(text(note).font(style(12.0, 400.0)).color(p.faint));
        }
    }
    for step in steps {
        body = body.child(match step {
            Step::Said(t) => text(t.clone())
                .font(style(12.5, 400.0))
                .color(p.text)
                .selectable(true),
            Step::Called(title, st) => step_row(p, title, *st),
        });
    }
    col()
        .key(format!("sub-view-{}", sub.call))
        .w_full()
        .h_full()
        .child(detail_head(
            p,
            sub.title.clone(),
            false,
            sub.runs().then(|| stop_sub(p, &sub.call)),
        ))
        .child(
            text(sub_detail(sub))
                .font(style(11.5, 400.0))
                .color(p.muted)
                .px(12.0)
                .py(8.0),
        )
        .child(
            el().key("sub-steps")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::stick_bottom())
                .child(body),
        )
}

fn step_row(p: &Pal, title: &str, st: ToolCallStatus) -> El {
    let live = matches!(st, ToolCallStatus::Pending | ToolCallStatus::InProgress);
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(dot(p, live, st == ToolCallStatus::Failed))
        .child(
            text(title.to_owned())
                .font(style(12.0, 400.0))
                .color(p.muted)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

pub fn view(s: &Host, p: &Pal) -> El {
    let b = &s.panel.background;
    match &b.open {
        Some(Open::Job(id)) => {
            if let Some(j) = b.jobs.iter().find(|j| &j.id == id) {
                return job_view(s, p, j);
            }
        }
        Some(Open::Sub(call)) => {
            if let Some(sub) = b.subs.iter().find(|x| &x.call == call) {
                return sub_view(s, p, sub);
            }
        }
        Some(Open::Shell(call)) => {
            if let Some(v) = super::shell::view(s, p, call) {
                return v;
            }
        }
        None => {}
    }
    col().key("background").w_full().h_full().child(list(s, p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn update(v: Value) -> SessionUpdate {
        serde_json::from_value(v).expect("an update")
    }

    #[test]
    fn a_subagent_is_known_by_its_call_and_gathers_its_own_calls() {
        let mut b = Background::default();
        b.note(
            "s",
            &update(
                json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read the docs",
            "status": "in_progress", "_meta": {"codezal": {"subagent": true}}}),
            ),
        );
        b.note(
            "s",
            &update(
                json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "read README.md",
            "_meta": {"codezal": {"parentToolCallId": "t1"}}}),
            ),
        );
        b.note(
            "s",
            &update(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
            "_meta": {"codezal": {"subagent": true, "subagentSessionId": "kid"}}}),
            ),
        );
        assert_eq!(b.subs.len(), 1);
        assert_eq!(b.subs[0].session.as_deref(), Some("kid"));
        assert_eq!(b.subs[0].calls.len(), 1);
        assert_eq!(b.busy(), 1);
        b.note("s", &update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"})));
        assert_eq!(b.busy(), 0);
        // Another session's news starts the lists afresh.
        b.note("other", &update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}})));
        assert!(b.subs.is_empty());
    }

    #[test]
    fn a_history_joins_what_was_said_and_ends_its_calls() {
        let u = [
            update(
                json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Look"}}),
            ),
            update(
                json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ing."}}),
            ),
            update(
                json!({"sessionUpdate": "tool_call", "toolCallId": "c", "title": "grep foo", "status": "in_progress"}),
            ),
            update(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "completed"}),
            ),
        ];
        assert_eq!(
            steps(&u),
            [
                Step::Said("Looking.".into()),
                Step::Called("grep foo".into(), ToolCallStatus::Completed)
            ]
        );
    }

    #[test]
    fn the_tail_of_a_long_output_starts_at_a_whole_line() {
        let dir = std::env::temp_dir().join(format!("czd-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.log");
        let line = "x".repeat(99) + "\n";
        std::fs::write(&path, line.repeat(1000)).unwrap();
        let (len, s) = tail(path.to_str().unwrap()).unwrap();
        assert_eq!(len, 100_000);
        assert!(s.starts_with('x') && s.lines().all(|l| l.len() == 99));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_composer_counts_what_runs_while_the_tab_is_hidden() {
        let mut s = Host::for_test("/p");
        assert_eq!(counted(&s), None);
        s.panel.background.subs.push(Sub {
            call: "c1".into(),
            title: "Look around".into(),
            status: ToolCallStatus::InProgress,
            session: None,
            calls: Vec::new(),
        });
        assert_eq!(counted(&s), Some(1));
        s.panel.open = true;
        s.panel.active = Some(super::super::Tab::Background);
        assert_eq!(counted(&s), None);
    }
}
