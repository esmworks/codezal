//! The window's state, and what the timeline, the composer and the dock ask of it.

use std::cell::RefCell;
use std::collections::HashMap;

use codezal_protocol::{
    PermissionOption, PermissionOutcome, QuestionAnswer, QuestionResponse,
    RequestPermissionResponse,
};
use opencode_kit::model::{Field, FieldKind, FieldOption, ModelRef, Pending, Transcript};
use rune::{El, TextEdit, Tx};
use rune_knobs::Knobs;
use serde_json::Value;
use session_view::composer::ComposerHost;
use session_view::dock::{Dock, DockHost};
use session_view::palette::Pal;
use session_view::{TimelineHost, ViewState};
use tokio::sync::oneshot;

use crate::agent::{Agent, Ask, Incoming};
use crate::fold::Fold;

/// The id the timeline shows before a session is opened: the first message opens one.
pub const DRAFT: &str = "draft";

pub struct Host {
    pub knobs: Knobs,
    pub clock: f64,
    pub now_ms: i64,
    pub view: ViewState,
    pub edit: TextEdit,
    pub dock: Dock,
    pub agent: Option<Agent>,
    /// The agent's name in `agents`, or the subscription's; `None` for Codezal's own.
    pub agent_name: Option<String>,
    /// The agent as it described itself once started; `None` until then.
    pub peer: Option<codezal_client::Peer>,
    /// What the agent is doing when it is not ready: starting, or why it stopped.
    pub status: Option<String>,
    pub cwd: String,
    pub session: Option<String>,
    pub fold: RefCell<Fold>,
    /// A turn of the open session is running.
    pub live: bool,
    /// A session is being opened; what the person typed meanwhile waits for it.
    pub opening: bool,
    pub queued: Option<String>,
    pub sessions: Vec<Value>,
    pub sidebar: crate::sidebar::Sidebar,
    pub settings: crate::settings::Settings,
    /// The composer's mode, model and thinking for the chat it sends to, and the session opened ahead on the home
    /// screen.
    pub choices: crate::choices::State,
    /// The model list that opens from the composer.
    pub models: crate::models::State,
    pub cards: crate::cards::State,
    pub search: crate::search::State,
    /// The row under each of the person's messages.
    pub prompts: crate::prompts::State,
    /// The logo and the home screen's texture, decoded once the window is set up.
    pub art: Option<crate::home::Art>,
    /// The person's first name, for the greeting.
    pub name: Option<String>,
    /// Wakes the window; the panel's threads call it when their answers are in.
    pub waker: Option<rune::Waker>,
    pub panel: crate::panel::Panel,
    pub pending: Vec<Pending>,
    permissions: HashMap<
        String,
        (
            oneshot::Sender<RequestPermissionResponse>,
            Vec<PermissionOption>,
        ),
    >,
    questions: HashMap<String, (oneshot::Sender<QuestionResponse>, usize)>,
    /// Set once the first thing asked for at start (a prompt, or a session to open) is done, so a headless
    /// capture waits for it.
    pub settled: bool,
    /// A stored session asked for by id, opened in its own folder once the session list arrives.
    pub wanted: Option<String>,
    /// A list of the sessions was asked for because the open one was not in the last.
    relisting: bool,
}

impl Host {
    /// Whether the agent is another ACP agent rather than Codezal's own: it answers none of the `_codezal/*`
    /// requests, so what needs them is neither asked nor offered.
    pub fn foreign(&self) -> bool {
        self.peer.as_ref().is_some_and(|p| !p.codezal)
    }

    pub fn new(cwd: String) -> Self {
        Host {
            knobs: Knobs::default(),
            clock: 0.0,
            now_ms: now_ms(),
            view: ViewState::default(),
            edit: TextEdit::new(""),
            dock: Dock::default(),
            peer: None,
            agent: None,
            agent_name: None,
            status: Some("Starting codezal…".into()),
            cwd,
            session: None,
            fold: RefCell::new(Fold::new(DRAFT)),
            live: false,
            opening: false,
            queued: None,
            sessions: Vec::new(),
            sidebar: crate::sidebar::Sidebar::load(),
            settings: crate::settings::Settings::load(),
            choices: crate::choices::State::default(),
            models: crate::models::State::default(),
            cards: crate::cards::State::default(),
            search: crate::search::State::default(),
            prompts: crate::prompts::State::default(),
            art: None,
            name: None,
            waker: None,
            panel: crate::panel::Panel::default(),
            pending: Vec::new(),
            permissions: HashMap::new(),
            questions: HashMap::new(),
            settled: false,
            wanted: None,
            relisting: false,
        }
    }

    pub fn ask(&self, ask: Ask) {
        // An agent that keeps no list of sessions would only answer with an error each time the list is read.
        if matches!(ask, Ask::List) && self.peer.as_ref().is_some_and(|p| !p.list_sessions) {
            return;
        }
        if let Some(a) = &self.agent {
            a.ask(ask);
        }
    }

    /// The model the chat's next reply is written by, as its choices say.
    fn model_now(&self) -> Option<ModelRef> {
        let (_, c) = crate::choices::current(self)?;
        let id = c.model.as_ref()?.current.clone();
        (!id.is_empty()).then(|| ModelRef {
            id,
            ..ModelRef::default()
        })
    }

    pub fn session_id(&self) -> &str {
        self.session.as_deref().unwrap_or(DRAFT)
    }

    /// An empty conversation in the current folder; the first message opens its session.
    pub fn new_session(&mut self) {
        self.leave();
        self.fold = RefCell::new(Fold::new(DRAFT));
    }

    /// Opens a stored session: the agent replays its history into a fresh fold.
    pub fn open_session(&mut self, id: &str, cwd: &str) {
        self.leave();
        self.cwd = cwd.to_owned();
        self.fold = RefCell::new(Fold::replay(id));
        self.session = Some(id.to_owned());
        self.opening = true;
        self.ask(Ask::Load {
            session: id.to_owned(),
            cwd: cwd.to_owned(),
        });
    }

    /// Starts `launch` in place of the agent in use. What belonged to the old one goes with it: its chats, the
    /// choices it offered, its models and its plan's card; the window starts over on the home screen.
    pub fn restart_agent(&mut self, launch: codezal_client::Launch) {
        self.new_session();
        self.agent = None;
        self.peer = None;
        self.status = Some(match &launch.name {
            None => "Starting codezal…".into(),
            Some(n) => format!("Starting {n}…"),
        });
        self.agent_name = launch.name.clone();
        self.sessions.clear();
        self.wanted = None;
        self.relisting = false;
        self.queued = None;
        self.choices = crate::choices::State::default();
        crate::models::forget(self);
        self.cards = crate::cards::State::default();
        self.prompts = crate::prompts::State::default();
        self.settings.connection = Default::default();
        self.settings.model = Default::default();
        if let Some(wake) = self.waker.clone() {
            self.agent = Some(Agent::start(Ok(launch), wake));
        }
    }

    /// Stops what the session left had running, closes it in the agent and forgets its questions: their answers
    /// would go nowhere.
    fn leave(&mut self) {
        if let Some(s) = self.session.clone() {
            if self.live {
                self.ask(Ask::Cancel { session: s.clone() });
            }
            self.ask(Ask::Close { session: s });
        }
        self.session = None;
        self.live = false;
        self.opening = false;
        self.pending.clear();
        self.permissions.clear();
        self.questions.clear();
        self.choices.error = None;
    }

    /// Opens the panel, on the Files tab the first time, or closes it.
    pub fn toggle_panel(&mut self) {
        if self.panel.open {
            self.panel.open = false;
            self.panel.full = false;
            return;
        }
        self.panel.open = true;
        if let Some(tab) = self.panel.active {
            let wake = self.waker.clone();
            self.panel.show(tab, &self.cwd, wake.as_ref());
        }
    }

    /// Looks again at the folder's changes and files.
    pub fn refresh_changes(&mut self) {
        let wake = self.waker.clone();
        self.panel.stale(&self.cwd, wake.as_ref());
    }

    /// Nothing is open or on its way: the window shows the home screen.
    pub fn on_home(&self) -> bool {
        self.session.is_none() && self.queued.is_none() && !self.opening
    }

    pub fn send(&mut self, text: String) {
        // A mode or model just picked is set before the message that is to run with it.
        if crate::choices::hold(self, &text) {
            return;
        }
        match self.session.clone() {
            Some(session) if !self.opening => {
                let model = self.model_now();
                let mut fold = self.fold.borrow_mut();
                fold.model = model;
                fold.user(&text, self.now_ms);
                drop(fold);
                self.live = true;
                self.ask(Ask::Prompt { session, text });
            }
            None if !self.opening => {
                if let Some(session) = crate::choices::take_ahead(self) {
                    // The session opened ahead for the home screen becomes this chat.
                    self.fold = RefCell::new(Fold::new(&session));
                    self.session = Some(session);
                    self.ask(Ask::List);
                    self.send(text);
                    return;
                }
                self.queued = Some(text);
                self.opening = true;
                // One on its way for this folder is waited for rather than opening a second.
                if !crate::choices::coming(self) {
                    self.ask(Ask::New {
                        cwd: self.cwd.clone(),
                    });
                }
            }
            _ => {
                self.queued = Some(text);
            }
        }
    }

    /// Takes in what the agent sent; true when anything changed.
    pub fn drain(&mut self) -> bool {
        let Some(agent) = &self.agent else {
            return false;
        };
        let news = agent.drain();
        let changed = !news.is_empty();
        for m in news {
            self.take(m);
        }
        changed
    }

    fn take(&mut self, m: Incoming) {
        let now = self.now_ms;
        match m {
            Incoming::Ready(peer) => {
                self.peer = Some(peer);
                self.status = None;
                self.ask(Ask::List);
            }
            Incoming::Gone(why) => {
                self.status = Some(why);
                self.live = false;
                self.opening = false;
                self.settled = true;
                // An answer on its way is lost with codezal; the card asks again once it is back.
                self.cards.quota.waiting = false;
                crate::prompts::gone(self);
            }
            Incoming::Update(n) => {
                if self.session.as_deref() == Some(n.session_id.as_str()) {
                    self.fold.borrow_mut().apply(&n.update, now);
                    self.panel.background.note(&n.session_id, &n.update);
                    // A new chat is kept, and listed, from its first message on, which the list asked for when
                    // it opened may have come too early to hold; its turn's news says it is there by now.
                    let listed = self
                        .sessions
                        .iter()
                        .any(|v| v["sessionId"].as_str() == Some(n.session_id.as_str()));
                    if !listed && !self.relisting {
                        self.relisting = true;
                        self.ask(Ask::List);
                    }
                }
            }
            Incoming::Woken { session } => {
                if self.session.as_deref() == Some(session.as_str()) {
                    self.live = true;
                    let model = self.model_now();
                    self.fold.borrow_mut().model = model;
                }
            }
            Incoming::Opened {
                session,
                cwd,
                state,
            } => {
                self.opening = false;
                self.cwd = cwd;
                crate::choices::opened(self, &session, &state);
                if self.session.as_deref() == Some(session.as_str()) {
                    // A loaded session: its history has been replayed.
                    self.fold.borrow_mut().replayed(now);
                    if self.queued.is_none() {
                        self.settled = true;
                    }
                } else {
                    // A new one: the message that asked for it is sent into it below.
                    self.fold = RefCell::new(Fold::new(&session));
                    self.session = Some(session);
                }
                crate::prompts::changed(self);
                if let Some(text) = self.queued.take() {
                    self.send(text);
                }
                self.ask(Ask::List);
            }
            Incoming::Failed(why) => {
                // A list asked for again may be what failed; the next news may ask once more.
                self.relisting = false;
                self.opening = false;
                self.status = Some(why);
                self.settled = true;
            }
            Incoming::Ended { session, how } => {
                if self.session.as_deref() == Some(session.as_str()) {
                    self.fold.borrow_mut().end(how, now);
                    self.live = false;
                    self.pending.retain(|p| p.session() != session);
                    self.settled = true;
                }
                crate::prompts::changed(self);
                self.ask(Ask::List);
                // The turn may have changed the folder's files, and used some of the plan.
                self.refresh_changes();
                self.cards.quota.stale = true;
            }
            Incoming::Settings(answer) => crate::settings::take(self, answer),
            Incoming::Prepared { cwd, result } => crate::choices::prepared(self, cwd, result),
            Incoming::Models(result) => crate::models::listed(self, result),
            Incoming::Quota { provider, result } => {
                crate::cards::quota::taken(self, provider, result)
            }
            Incoming::Configured {
                session,
                config,
                value,
                result,
            } => crate::choices::configured(self, session, config, value, result),
            Incoming::Changed => {
                self.sidebar.error = None;
                self.ask(Ask::List);
            }
            Incoming::Refused(why) => {
                self.sidebar.error = Some(why);
                self.ask(Ask::List);
            }
            Incoming::Jobs { session, result } => self.panel.background.jobs_in(&session, result),
            Incoming::Checkpoints { session, result } => {
                crate::prompts::taken(self, session, result)
            }
            Incoming::Rewound { session, result } => crate::prompts::rewound(self, session, result),
            Incoming::Forked { cwd, result } => crate::prompts::forked(self, cwd, result),
            Incoming::History {
                session,
                call,
                updates,
            } => self.panel.background.history_in(&session, &call, updates),
            Incoming::Sessions(list) => {
                self.relisting = false;
                if let Some(id) = self.wanted.take() {
                    let cwd = list
                        .iter()
                        .find(|v| v["sessionId"].as_str() == Some(id.as_str()))
                        .and_then(|v| v["cwd"].as_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| self.cwd.clone());
                    self.open_session(&id, &cwd);
                }
                self.sessions = list;
                crate::sidebar::listed(self);
                // Nothing was asked for at start: with the list in, the window is as ready as it gets.
                self.settled |= !self.opening && self.session.is_none();
            }
            Incoming::Permission { request, reply } => {
                let id = request.tool_call.tool_call_id.clone();
                let action = request
                    .tool_call
                    .title
                    .clone()
                    .unwrap_or_else(|| "Run a tool".into());
                let resources = request
                    .tool_call
                    .locations
                    .iter()
                    .flatten()
                    .map(|l| l.path.clone())
                    .collect();
                let can_save = request.options.iter().any(|o| o.kind == "allow_always");
                // Auto mode says why it asks, since in that mode most calls are not asked about.
                let message = request
                    .tool_call
                    .meta
                    .as_ref()
                    .and_then(|m| m.pointer("/codezal/askReason"))
                    .and_then(Value::as_str)
                    .map(crate::words::ask_reason)
                    .unwrap_or_default();
                self.pending.push(Pending::Permission {
                    id: id.clone(),
                    session: request.session_id.clone(),
                    action,
                    resources,
                    message,
                    input: Vec::new(),
                    can_save,
                    required: true,
                });
                self.permissions.insert(id, (reply, request.options));
            }
            Incoming::Question { request, reply } => {
                let id = request.tool_call_id.clone();
                let fields = request
                    .questions
                    .iter()
                    .enumerate()
                    .map(|(i, q)| Field {
                        key: format!("q{i}"),
                        title: q.question.clone(),
                        description: String::new(),
                        kind: if q.multiple {
                            FieldKind::Multi
                        } else {
                            FieldKind::Text
                        },
                        options: q
                            .options
                            .iter()
                            .map(|o| FieldOption {
                                value: o.label.clone(),
                                label: o.label.clone(),
                                description: o.description.clone().unwrap_or_default(),
                            })
                            .collect(),
                        custom: true,
                        required: true,
                        min_items: None,
                        max_items: None,
                    })
                    .collect();
                let title = request
                    .questions
                    .first()
                    .and_then(|q| q.header.clone())
                    .unwrap_or_default();
                self.pending.push(Pending::Form {
                    id: id.clone(),
                    session: request.session_id.clone(),
                    directory: None,
                    title,
                    fields,
                });
                self.questions.insert(id, (reply, request.questions.len()));
            }
        }
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl TimelineHost for Host {
    fn knobs(&self) -> &Knobs {
        &self.knobs
    }
    fn clock(&self) -> f64 {
        self.clock
    }
    fn now_ms(&self) -> i64 {
        self.now_ms
    }
    fn active_session_id(&self) -> Option<&str> {
        Some(self.session_id())
    }
    fn with_transcript<R>(&self, session: &str, f: impl FnOnce(&Transcript) -> R) -> Option<R> {
        let fold = self.fold.borrow();
        (fold.transcript.session == session).then(|| f(&fold.transcript))
    }
    fn is_session_live(&self, session: &str) -> bool {
        self.live && session == self.session_id()
    }
    fn session_directory(&self, _session: &str) -> Option<&str> {
        Some(&self.cwd)
    }
    /// Text shows whole instead of being paced in; a headless capture asks for it, since its clock does not run.
    fn reduced_motion(&self) -> bool {
        std::env::args().any(|a| a == "--reduced-motion")
    }
    /// Copy lives in the row under the message, with going back and branching.
    fn user_menu(&self, _p: &Pal, _s: &str, _id: &str, _body: &str, _pending: bool) -> Option<El> {
        None
    }
    fn user_status(&self, p: &Pal, id: &str) -> Option<El> {
        crate::prompts::view(self, p, id)
    }
    fn user_status_version(&self, id: &str) -> u64 {
        crate::prompts::version(self, id)
    }
    /// The model's name as the model list gives it, where the chat still lists it.
    fn model_name(&self, model: &ModelRef) -> String {
        crate::choices::current(self)
            .and_then(|(_, c)| c.model.as_ref())
            .and_then(|m| m.options.iter().find(|(v, _)| *v == model.id))
            .map_or_else(|| model.id.clone(), |(_, name)| name.clone())
    }
    session_view::delegate_view_state!(view);
}

impl ComposerHost for Host {
    fn composer_edit(&self) -> &TextEdit {
        &self.edit
    }
    fn composer_edit_mut(&mut self) -> &mut TextEdit {
        &mut self.edit
    }
    fn composer_send(&mut self, tx: &mut Tx) {
        let typed = self.edit.text.trim().to_owned();
        if typed.is_empty() || self.live {
            return;
        }
        self.send(typed);
        self.edit = TextEdit::new("");
        self.edit.focused = true;
        tx.instant();
    }
    fn composer_stop(&mut self, tx: &mut Tx) {
        if let Some(s) = self.session.clone() {
            self.ask(Ask::Cancel { session: s });
        }
        tx.instant();
    }
    fn composer_placeholder(&self) -> String {
        if self.on_home() {
            crate::words::what_now().to_owned()
        } else {
            crate::words::go_on().to_owned()
        }
    }
    fn composer_face(&self, p: &Pal) -> Option<Vec<El>> {
        session_view::dock::face(self, p)
    }
    fn composer_face_transition(&self) -> rune::Transition {
        session_view::dock::face_transition(&self.knobs)
    }
    fn composer_face_bare(&self) -> bool {
        session_view::dock::bare(self)
    }
    fn composer_toolbar_items(&self, p: &Pal, _scope: &str, _queues: bool) -> Vec<El> {
        crate::choices::toolbar(self, p)
    }
    fn composer_below_toolbar(&self, p: &Pal) -> Option<El> {
        crate::choices::trouble(self, p)
    }
}

impl DockHost for Host {
    fn dock(&self) -> &Dock {
        &self.dock
    }
    fn dock_mut(&mut self) -> &mut Dock {
        &mut self.dock
    }
    fn dock_pending(&self, id: &str) -> Vec<Pending> {
        self.pending
            .iter()
            .filter(|p| p.session() == id)
            .cloned()
            .collect()
    }
    fn dock_parent(&self, _id: &str) -> Option<String> {
        None
    }
    /// The dock's choices ("once", "always", "reject") answered with the agent's option of that kind.
    fn dock_reply_permission(&mut self, id: &str, decision: &str) {
        self.pending.retain(|p| p.id() != id);
        let Some((reply, options)) = self.permissions.remove(id) else {
            return;
        };
        let kind = match decision {
            "always" => "allow_always",
            "once" => "allow_once",
            _ => "reject_once",
        };
        let outcome = match options
            .iter()
            .find(|o| o.kind == kind)
            .or_else(|| options.iter().find(|o| o.kind.starts_with(&kind[..5])))
        {
            Some(o) => PermissionOutcome::Selected {
                option_id: o.option_id.clone(),
            },
            None => PermissionOutcome::Cancelled,
        };
        let _ = reply.send(RequestPermissionResponse { outcome });
    }
    fn dock_submit_form(&mut self, id: &str) {
        self.pending.retain(|p| p.id() != id);
        let Some((reply, count)) = self.questions.remove(id) else {
            return;
        };
        let answers = (0..count)
            .map(|i| {
                let key = format!("{id}/q{i}");
                let selected = self.dock.picks.get(&key).cloned().unwrap_or_default();
                let text = self
                    .dock
                    .custom_on(&key)
                    .then(|| self.dock.typed.get(&key).map(|t| t.text.trim().to_owned()))
                    .flatten()
                    .filter(|t| !t.is_empty());
                QuestionAnswer { selected, text }
            })
            .collect();
        self.dock.forget(id);
        let _ = reply.send(QuestionResponse::Answered { answers });
    }
    fn dock_dismiss_form(&mut self, id: &str) {
        self.pending.retain(|p| p.id() != id);
        self.dock.forget(id);
        if let Some((reply, _)) = self.questions.remove(id) {
            let _ = reply.send(QuestionResponse::Cancelled);
        }
    }
    fn dock_waiting(&self, id: &str) -> bool {
        self.pending.iter().any(|p| p.id() == id)
    }
}
