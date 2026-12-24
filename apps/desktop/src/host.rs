//! The window's state, and what the timeline, the composer and the dock ask of it.

use std::collections::HashMap;

use codezal_protocol::{
    PermissionOption, PermissionOutcome, QuestionAnswer, QuestionResponse,
    RequestPermissionResponse,
};
use opencode_kit::model::{
    Attachment, Field, FieldKind, FieldOption, ModelRef, Pending, Transcript,
};
use rune::{El, TextEdit, Tx};
use rune_knobs::Knobs;
use serde_json::Value;
use session_view::composer::ComposerHost;
use session_view::dock::{Dock, DockHost};
use session_view::palette::Pal;
use session_view::{TimelineHost, ViewState};
use tokio::sync::oneshot;

use crate::agent::{Ask, Incoming};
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
    /// Codezal's own agent and the other one in use, if any.
    pub pool: crate::pool::Pool,
    /// The agent of the chat shown, and of a new chat on the home screen: its name in `agents`, or the
    /// subscription's; `None` for Codezal's own.
    pub chat_agent: Option<String>,
    /// The agent new chats start on, as picked last; `None` for Codezal's own.
    pub new_agent: Option<String>,
    /// The chats started here with another agent, listed beside Codezal's own.
    pub record: crate::record::Record,
    /// The file the record is kept in; none in tests, which keep nothing.
    record_path: Option<std::path::PathBuf>,
    /// What Codezal's own agent is doing when it is not ready: starting, or why it stopped.
    pub status: Option<String>,
    pub cwd: String,
    pub session: Option<String>,
    pub fold: Fold,
    /// A turn of the open session is running.
    pub live: bool,
    /// A session is being opened; what the person typed meanwhile waits for it.
    pub opening: bool,
    pub queued: Option<String>,
    /// The pictures in the composer, and those of a message waiting to go out.
    pub attach: crate::attach::State,
    /// The chats left while their turn runs.
    pub away: crate::away::State,
    pub steer: crate::steer::State,
    pub rail: crate::rail::State,
    pub compose: crate::compose::State,
    pub suggest: crate::suggest::State,
    /// Find in the chat shown.
    pub find: crate::find::Find,
    /// The apps the chat's folder can open in.
    pub open_in: crate::open_in::State,
    /// Where the timeline reads the pictures replies show.
    pub reply_pictures: crate::reply_pictures::State,
    /// The cards saying a chat not shown needs the person.
    pub notify: crate::notify::State,
    /// What keeps the open chat, or the home screen's next one, from working, said above the composer.
    pub alert: crate::alert::State,
    /// A newer version of the window, from looking for one to restarting into it.
    pub update: crate::update::State,
    /// The chats' standing goals (`/goal`).
    pub goal: crate::goal::State,
    /// The chats' side chats and the panel's question.
    pub side: crate::side::State,
    /// The chats' shadow reviews.
    pub review: crate::review::State,
    /// What is selected in the timeline, for the composer to quote.
    pub quote: Option<String>,
    pub sessions: Vec<Value>,
    pub sidebar: crate::sidebar::Sidebar,
    pub settings: crate::settings::Settings,
    /// The composer's mode, model and thinking for the chat it sends to, and the session opened ahead on the home
    /// screen.
    pub choices: crate::choices::State,
    /// Whether new chats get a worktree of their own, and where the open chat's stands.
    pub worktree: crate::worktree::State,
    /// The model list that opens from the composer.
    pub models: crate::models::State,
    pub cards: crate::cards::State,
    /// The commands another agent left running in the background, by chat.
    pub detached: crate::detached::Detached,
    pub subagents: crate::subagent::Subagents,
    pub search: crate::search::State,
    /// The row under each of the person's messages.
    pub prompts: crate::prompts::State,
    /// A chat on its way to another agent, and the conversations so far of the chats that were moved.
    pub handoff: crate::handoff::State,
    /// The logo and the home screen's texture, decoded once the window is set up.
    pub art: Option<crate::home::Art>,
    /// The person's first name, for the greeting.
    pub name: Option<String>,
    /// Wakes the window; the panel's threads call it when their answers are in.
    pub waker: Option<rune::Waker>,
    pub panel: crate::panel::Panel,
    pub pending: Vec<Pending>,
    pub(crate) permissions: HashMap<
        String,
        (
            oneshot::Sender<RequestPermissionResponse>,
            Vec<PermissionOption>,
        ),
    >,
    pub(crate) questions: HashMap<String, (oneshot::Sender<QuestionResponse>, usize)>,
    /// Set once the first thing asked for at start (a prompt, or a session to open) is done, so a headless
    /// capture waits for it.
    pub settled: bool,
    /// A stored session asked for by id, opened in its own folder once the session list arrives.
    pub wanted: Option<String>,
    /// A list of the sessions was asked for because the open one was not in the last.
    relisting: bool,
    /// A pop-up menu the window draws itself, where the system has none (Linux).
    pub popup: Option<rune::PopupMenuRequest>,
}

impl Host {
    /// Whether the chat shown is with another ACP agent rather than Codezal's own: it answers none of the
    /// `_codezal/*` requests, so what needs them is neither asked nor offered.
    pub fn foreign(&self) -> bool {
        self.chat_agent.is_some()
    }

    /// The chat's agent as it described itself, once it has.
    pub fn peer(&self) -> Option<&codezal_client::Peer> {
        self.pool.get(self.chat_agent.as_deref())?.peer.as_ref()
    }

    /// Starts the chat's agent when it is another that does not run, or has stopped since.
    pub fn ensure_agent(&mut self) {
        let Some(name) = self.chat_agent.clone() else {
            return;
        };
        if self.pool.get(Some(&name)).is_some_and(|r| !r.gone) {
            return;
        }
        if let Some(wake) = self.waker.clone() {
            let busy = crate::away::busy(self);
            self.pool
                .start_other(&name, crate::agents::launch(&name), wake, &busy);
        }
    }

    /// Why the chat's agent cannot be asked now: starting, or why it stopped.
    pub fn agent_trouble(&self) -> Option<&str> {
        match &self.chat_agent {
            None => self.status.as_deref(),
            Some(n) => match self.pool.get(Some(n)) {
                Some(r) => r.status.as_deref(),
                None => Some("starting"),
            },
        }
    }

    pub fn new(cwd: String) -> Self {
        let mut s = Host::bare(cwd);
        s.worktree = crate::worktree::State::load();
        s.record_path = crate::record::path();
        s.record = crate::record::Record::load(s.record_path.as_deref());
        crate::welcome::known(&mut s);
        let quota = s
            .record_path
            .as_deref()
            .and_then(|p| Some(p.parent()?.join("desktop-quota.json")));
        s.cards.quota.load(quota);
        s.compose.history.load(crate::compose::history::path());
        for c in &s.record.chats {
            s.pool
                .sessions
                .insert(c.session_id.clone(), c.agent.clone());
        }
        // Listed before Codezal's agent answers with its own.
        s.sessions = s.record.merge(Vec::new());
        s
    }

    /// A window with nothing started and nothing read but the settings, for tests.
    #[cfg(test)]
    pub fn for_test(cwd: &str) -> Self {
        let mut s = Host::bare(cwd.to_owned());
        // A test's chats work in its folder unless the test is about worktrees.
        s.worktree.setting = codezal_worktree::Use::Never;
        s
    }

    fn bare(cwd: String) -> Self {
        Host {
            knobs: Knobs::default(),
            clock: 0.0,
            now_ms: now_ms(),
            view: ViewState::default(),
            edit: TextEdit::new(""),
            dock: Dock::default(),
            pool: crate::pool::Pool::default(),
            record: crate::record::Record::default(),
            record_path: None,
            chat_agent: None,
            new_agent: None,
            status: Some("Starting codezal…".into()),
            cwd,
            session: None,
            fold: Fold::new(DRAFT),
            live: false,
            opening: false,
            queued: None,
            attach: Default::default(),
            away: Default::default(),
            steer: Default::default(),
            rail: Default::default(),
            compose: Default::default(),
            suggest: Default::default(),
            find: Default::default(),
            open_in: Default::default(),
            reply_pictures: Default::default(),
            notify: Default::default(),
            alert: Default::default(),
            update: Default::default(),
            goal: Default::default(),
            side: Default::default(),
            review: Default::default(),
            quote: None,
            sessions: Vec::new(),
            sidebar: crate::sidebar::Sidebar::load(),
            settings: crate::settings::Settings::load(),
            choices: crate::choices::State::default(),
            worktree: crate::worktree::State::default(),
            models: crate::models::State::default(),
            cards: crate::cards::State::default(),
            detached: crate::detached::Detached::default(),
            subagents: crate::subagent::Subagents::default(),
            search: crate::search::State::default(),
            prompts: crate::prompts::State::default(),
            handoff: Default::default(),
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
            popup: None,
        }
    }

    /// Sends `ask` to the agent it is for: Codezal's own for its list of chats, its providers, the plan and the
    /// settings; a session's own agent for what is about a session; the chat's agent for a new session.
    pub fn ask(&self, ask: Ask) {
        let target = if ask.codezal_only() {
            None
        } else if let Some(id) = ask.session() {
            self.pool.agent_of(id)
        } else {
            self.chat_agent.as_deref()
        };
        if let Some(r) = self.pool.get(target) {
            r.agent.ask(ask);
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
        crate::worktree::leave(self);
        self.leave();
        crate::compose::drafts::restore(self, DRAFT);
        self.handoff.moving = None;
        self.fold = Fold::new(DRAFT);
        if self.chat_agent != self.new_agent {
            // The session opened ahead was the other agent's: one is opened with this one instead.
            self.chat_agent = self.new_agent.clone();
            self.choices.stale = true;
            crate::choices::let_go_stale(self);
            self.ensure_agent();
        }
    }

    /// Opens a stored session: the agent replays its history into a fresh fold.
    pub fn open_session(&mut self, id: &str, cwd: &str) {
        self.sidebar.unread.remove(id);
        crate::worktree::leave(self);
        let cwd = &crate::worktree::reopen(self, cwd);
        self.leave();
        crate::subagent::back(self);
        crate::compose::drafts::restore(self, id);
        self.handoff.moving = None;
        // A chat started with another agent is opened by that agent, started now if it does not run. The session
        // opened ahead for new chats is let go of when that is another agent, which may stop the one it is on.
        let agent = self.pool.agent_of(id).map(str::to_owned);
        if agent != self.chat_agent {
            self.chat_agent = agent;
            self.choices.stale = true;
            crate::choices::let_go_stale(self);
        }
        self.ensure_agent();
        // A chat left while its turn ran is shown as it is now, the turn still going or done.
        if crate::away::back(self, id) {
            crate::prompts::changed(self);
            return;
        }
        self.cwd = cwd.to_owned();
        self.fold = Fold::replay(id);
        self.fold.kept = crate::turn_files::kept(id);
        crate::handoff::reopen(self, id);
        self.session = Some(id.to_owned());
        crate::steer::restore(self, id);
        self.opening = true;
        self.ask(Ask::Load {
            session: id.to_owned(),
            cwd: cwd.to_owned(),
        });
    }

    /// Makes `name` (Codezal's own for `None`) the agent of new chats, on the home screen. The session opened
    /// ahead for the old one is closed; Codezal's own keeps running for the list of chats.
    pub fn use_agent(&mut self, name: Option<String>) {
        self.new_agent = name;
        self.queued = None;
        crate::attach::give_back(self);
        // A model picked for the agent left is not this one's.
        self.models.wanted = None;
        self.new_session();
        self.choices.stale = true;
        crate::choices::let_go_stale(self);
    }

    /// Leaves the chat shown: closes its session in the agent and forgets what it asked, whose answers would go
    /// nowhere; one whose turn runs goes on away instead (see [`crate::away`]).
    pub(crate) fn leave(&mut self) {
        let left = self.session_id().to_owned();
        if let Some(s) = self.session.clone()
            && !crate::away::keep(self)
        {
            if self.live {
                self.ask(Ask::Cancel { session: s.clone() });
            }
            self.detached.forget(&s);
            self.ask(Ask::Close { session: s });
        }
        self.session = None;
        self.live = false;
        self.opening = false;
        // A message waiting for a session that is no longer wanted goes back to the composer, not into the next
        // chat opened.
        self.give_back();
        crate::away::keep_asks(self);
        // What was said of the chat left is not of the next one.
        crate::alert::clear(self);
        self.steer.note = None;
        // What is typed stays with the chat it was typed in.
        crate::compose::drafts::keep(self, &left);
        // A file a turn of this chat changed is that chat's; the next one does not show it.
        self.panel.close_tab(crate::panel::Tab::TurnFile);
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
        self.fresh() && self.handoff.moving.is_none()
    }

    /// No session is open or on its way: the next message opens one, for a new chat or a chat moving to another
    /// agent.
    pub fn fresh(&self) -> bool {
        self.session.is_none() && self.queued.is_none() && !self.opening
    }

    /// Where the conversations so far of the chats moved to another agent are kept, beside the record.
    pub fn kept_dir(&self) -> Option<std::path::PathBuf> {
        Some(
            self.record_path
                .as_deref()?
                .parent()?
                .join("desktop-earlier"),
        )
    }

    pub fn send(&mut self, text: String) {
        self.ensure_agent();
        // A mode or model just picked is set before the message that is to run with it.
        if crate::choices::hold(self, &text) {
            return;
        }
        match self.session.clone() {
            Some(session) if !self.opening => {
                crate::review::sending(self, &session);
                let sent = crate::handoff::wrap(self, &session, &text);
                if let Some(agent) = self.pool.agent_of(&session).map(str::to_owned) {
                    self.note_chat(&session, &agent, &text);
                }
                let model = self.model_now();
                let images = crate::attach::sending(self);
                let fold = &mut self.fold;
                fold.model = model;
                fold.user_with(&text, &images, self.now_ms);
                self.live = true;
                self.ask(Ask::Prompt {
                    session,
                    text: sent,
                    images,
                    cwd: Some(self.cwd.clone()),
                });
            }
            None if !self.opening => {
                if crate::worktree::moving(self, &text) {
                    return;
                }
                if let Some(session) = crate::choices::take_ahead(self) {
                    // The session opened ahead for the home screen becomes this chat.
                    self.fold = crate::handoff::fold(self, &session);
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

    /// Keeps chat `session` on another agent in the record, so it is listed: its first message names it until the
    /// agent gives it a title.
    fn note_chat(&mut self, session: &str, agent: &str, text: &str) {
        let title = self.record.get(session).is_none().then(|| first_line(text));
        let now = chrono::Utc::now().to_rfc3339();
        self.record
            .touch(session, agent, &self.cwd, title.as_deref(), &now);
        self.keep_record();
    }

    /// Writes the record, and reads the list again so the sidebar shows it.
    pub fn keep_record(&mut self) {
        self.store_record();
        self.ask(Ask::List);
    }

    pub(crate) fn store_record(&self) {
        if let Err(e) = self.record.store(self.record_path.as_deref()) {
            eprintln!("codezal-desktop: could not keep the list of chats: {e}");
        }
    }

    /// Puts a message that was waiting for a new chat's session back in the composer, when no session came for it:
    /// the window goes back to the home screen with it, to send again or elsewhere.
    fn give_back(&mut self) {
        if self.session.is_none()
            && let Some(text) = self.queued.take()
        {
            crate::prompts::put_back(self, &text);
            crate::attach::give_back(self);
        }
    }

    /// Keeps the models another agent's session offers, for the model list to show before it runs again.
    fn note_models(&mut self, name: &str, state: &serde_json::Value) {
        let models = crate::choices::Choices::read(state)
            .model
            .map(|m| m.options)
            .unwrap_or_default();
        if self.record.keep_models(name, models) {
            self.store_record();
        }
    }

    /// Takes in what the agent sent; true when anything changed.
    pub fn drain(&mut self) -> bool {
        let news = self.pool.drain();
        let probed = self.pool.drain_probes();
        let changed = !news.is_empty() || !probed.is_empty();
        for (from, m) in news {
            match from {
                None => {
                    if let Some(m) = crate::side::intercept(self, m) {
                        self.take(m)
                    }
                }
                Some(name) => self.take_other(name, m),
            }
        }
        for (name, m) in probed {
            self.take_probe(name, m);
        }
        changed
    }

    /// What an agent started to learn its models sent: its session's options are kept as its models and it is
    /// stopped, or why none came is kept for the model list to say, until the next start.
    fn take_probe(&mut self, name: String, m: Incoming) {
        let why = match m {
            Incoming::Prepared {
                result: Ok((_, state)),
                ..
            } => {
                self.note_models(&name, &state);
                (!self.record.models.contains_key(&name))
                    .then(|| crate::words::offers_no_models().to_owned())
            }
            Incoming::Prepared {
                result: Err(why), ..
            }
            | Incoming::Gone(why) => Some(why),
            _ => return,
        };
        if let Some(why) = why {
            self.models.unknown.insert(name.clone(), why);
        }
        // Its session goes with its program.
        self.pool.probes.remove(&name);
    }

    /// What the other agent sent. Its start, stop and failures are its own, said where its chat is shown; they
    /// leave the window's status, which is Codezal's own agent's, alone. It is never asked for the list of chats.
    fn take_other(&mut self, name: String, m: Incoming) {
        let shown = self.chat_agent.as_deref() == Some(name.as_str());
        match m {
            Incoming::Ready(peer) => {
                if let Some(r) = self.pool.get_mut(Some(&name)) {
                    r.peer = Some(peer);
                    r.status = None;
                }
            }
            Incoming::Gone(why) => {
                if let Some(r) = self.pool.get_mut(Some(&name)) {
                    r.status = Some(why.clone());
                    r.gone = true;
                }
                crate::away::gone(self, Some(&name), &why);
                if shown {
                    if self.live {
                        let now = self.now_ms;
                        self.fold.end(crate::fold::Ended::Failed(why.clone()), now);
                    }
                    self.live = false;
                    self.opening = false;
                    self.settled = true;
                    self.give_back();
                    crate::alert::chat(self, why);
                    crate::prompts::gone(self);
                }
            }
            // A failure of an agent whose chat is not shown is of a chat left since; the one shown is not touched.
            Incoming::Failed(why) => {
                if shown {
                    self.opening = false;
                    self.settled = true;
                    self.give_back();
                    crate::alert::chat(self, why);
                }
            }
            Incoming::Sessions(_) => {}
            Incoming::Update(ref n) => {
                if let codezal_protocol::SessionUpdate::SessionInfoUpdate { title: Some(t), .. } =
                    &n.update
                    && self.record.retitle(&n.session_id, t)
                {
                    self.keep_record();
                }
                self.take(m);
            }
            Incoming::Opened {
                ref session,
                ref state,
                ..
            } => {
                self.note_models(&name, state);
                self.pool.sessions.insert(session.clone(), name);
                // Asked for while its chat was shown, and come after the window moved to a chat of another agent.
                if !shown {
                    self.ask(Ask::Close {
                        session: session.clone(),
                    });
                    return;
                }
                self.take(m);
            }
            Incoming::Ended { ref session, .. } => {
                // An answer counts as the chat's latest news, as a message does.
                if let Some(c) = self.record.get(session) {
                    let (agent, cwd) = (c.agent.clone(), c.cwd.clone());
                    let now = chrono::Utc::now().to_rfc3339();
                    self.record.touch(session, &agent, &cwd, None, &now);
                    self.store_record();
                }
                self.take(m);
            }
            Incoming::Prepared { cwd, result } => {
                if let Ok((session, state)) = &result {
                    self.note_models(&name, state);
                    self.pool.sessions.insert(session.clone(), name.clone());
                }
                crate::choices::prepared(self, Some(&name), cwd, result);
            }
            Incoming::Forked {
                result: Ok(ref v), ..
            } => {
                if let Some(id) = v["sessionId"].as_str() {
                    self.pool.sessions.insert(id.to_owned(), name);
                }
                self.take(m);
            }
            m => self.take(m),
        }
    }

    fn take(&mut self, m: Incoming) {
        let now = self.now_ms;
        match m {
            Incoming::Ready(peer) => {
                if let Some(r) = self.pool.own.as_mut() {
                    r.peer = Some(peer);
                    r.status = None;
                }
                self.status = None;
                self.ask(Ask::List);
                crate::settings::usage::look(self);
            }
            Incoming::Gone(why) => {
                if let Some(r) = self.pool.own.as_mut() {
                    r.status = Some(why.clone());
                    r.gone = true;
                }
                crate::away::gone(self, None, &why);
                // Reviews under way end with the agent.
                self.review.running.clear();
                self.status = Some(why);
                // An answer on its way is lost with codezal; the card asks again once it is back.
                self.cards.quota.waiting = false;
                // A chat on another agent goes on without it.
                if self.chat_agent.is_none() {
                    self.live = false;
                    self.opening = false;
                    self.settled = true;
                    self.give_back();
                    crate::prompts::gone(self);
                }
            }
            Incoming::Update(n) => {
                crate::goal::told(self, &n.session_id, &n.update);
                crate::review::told(self, &n.session_id, &n.update);
                // A plan's use is the agent's, whichever of its chats told it.
                if let codezal_protocol::SessionUpdate::UsageUpdate { meta: Some(m), .. } =
                    &n.update
                {
                    crate::cards::quota::told(self, &n.session_id, m);
                }
                // What a session's agent offers to run, for the composer's `/`; the session opened ahead for the
                // home screen hears it before any message.
                if let codezal_protocol::SessionUpdate::AvailableCommandsUpdate {
                    available_commands,
                } = &n.update
                {
                    crate::suggest::announced(self, &n.session_id, available_commands);
                }
                // A replayed history tells of commands that ended with the agent that ran them.
                let replayed =
                    self.session.as_deref() == Some(n.session_id.as_str()) && self.fold.replaying();
                if !replayed {
                    self.detached.note(&n.session_id, &n.update);
                }
                crate::subagent::note(self, &n.session_id, &n.update);
                if crate::away::update(self, &n) {
                    return;
                }
                if self.session.as_deref() == Some(n.session_id.as_str()) {
                    self.fold.apply(&n.update, now);
                    if matches!(
                        n.update,
                        codezal_protocol::SessionUpdate::CursorUpdate { .. }
                    ) {
                        crate::prompts::moved(self);
                    }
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
                    self.fold.model = model;
                }
            }
            Incoming::Opened {
                session,
                cwd,
                state,
            } => {
                // Only the chat being opened, or the new one a message waits for, is taken; one asked for before the
                // window moved to another chat is closed.
                let new = self.session.is_none() && self.opening;
                if self.session.as_deref() != Some(session.as_str()) && !new {
                    self.ask(Ask::Close { session });
                    return;
                }
                self.opening = false;
                self.cwd = cwd;
                crate::choices::opened(self, &session, &state);
                if self.session.as_deref() == Some(session.as_str()) {
                    // A loaded session: its history has been replayed.
                    self.fold.replayed(now);
                    crate::review::opened(self, &session);
                    if self.queued.is_none() {
                        self.settled = true;
                    }
                } else {
                    // A new one: the message that asked for it is sent into it below, after the model picked for
                    // it before it was there.
                    crate::models::apply_wanted(self, &session);
                    crate::worktree::opened(self, &session);
                    self.fold = crate::handoff::fold(self, &session);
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
                self.status = Some(why);
                // What failed with a chat of another agent shown was asked for before the window moved to it.
                if self.chat_agent.is_none() {
                    self.opening = false;
                    self.settled = true;
                    self.give_back();
                }
            }
            Incoming::Ended {
                session,
                how,
                usage,
                found,
            } => {
                crate::review::ended(self, &session, matches!(how, crate::fold::Ended::Done));
                crate::worktree::turn_ended(self, &session);
                if self.pool.agent_of(&session).is_none() {
                    crate::settings::usage::look(self);
                }
                crate::notify::tell(self, &session, crate::notify::News::Ended(&how));
                if crate::handoff::ended(self, &session, &how) {
                    self.ask(Ask::List);
                    return;
                }
                // After the hand-off's own end: a move that failed drops its session, which then has nothing to see.
                crate::sidebar::unseen(self, &session, &how);
                if crate::away::running(self, &session) {
                    crate::away::ended(self, &session, how, found);
                    self.ask(Ask::List);
                    self.cards.quota.stale = true;
                    return;
                }
                if self.session.as_deref() == Some(session.as_str()) {
                    let next = crate::steer::after(self, &session, &how, true);
                    self.fold.used(usage);
                    self.fold.end(how, now);
                    self.fold.found(found);
                    self.live = false;
                    self.pending.retain(|p| p.session() != session);
                    self.settled = true;
                    // What was held for the end of the turn goes now, as the next message.
                    if let Some(next) = next {
                        self.attach.out = next.images;
                        self.send(next.text);
                    }
                }
                crate::prompts::changed(self);
                self.ask(Ask::List);
                // The turn may have changed the folder's files, and used some of the plan.
                self.refresh_changes();
                self.cards.quota.stale = true;
            }
            Incoming::Steered {
                session,
                held,
                shown,
                result,
            } => crate::steer::answered(self, &session, held, &shown, result),
            Incoming::Settings(answer) => crate::settings::take(self, answer),
            Incoming::Prepared { cwd, result } => crate::choices::prepared(self, None, cwd, result),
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
            Incoming::SideStarted { parent, result } => crate::side::started(self, parent, result),
            Incoming::Reviewed {
                session,
                fresh,
                result,
            } => crate::review::taken(self, session, fresh, result),
            Incoming::Promoted { session, cwd } => {
                self.open_session(&session, &cwd);
                self.ask(Ask::List);
            }
            Incoming::Changed => {
                self.sidebar.error = None;
                self.ask(Ask::List);
            }
            Incoming::Refused(why) => {
                self.sidebar.error = Some(why);
                self.ask(Ask::List);
            }
            Incoming::Jobs { session, result } => {
                self.detached.listed(&session, &result);
                self.panel.background.jobs_in(&session, result)
            }
            Incoming::Checkpoints { session, result } => {
                crate::prompts::taken(self, session, result)
            }
            Incoming::Rewound { session, result } => crate::prompts::rewound(self, session, result),
            Incoming::Forked { cwd, result } => crate::prompts::forked(self, cwd, result),
            Incoming::History {
                session,
                call,
                updates,
            } => {
                crate::subagent::history_in(self, &call, &updates);
                self.panel.background.history_in(&session, &call, updates);
            }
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
                self.sessions = self.record.merge(list);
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
                crate::notify::tell(self, &request.session_id, crate::notify::News::Asks);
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
                crate::notify::tell(self, &request.session_id, crate::notify::News::Asks);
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
        let fold = &self.fold;
        if fold.transcript.session == session {
            return Some(f(&fold.transcript));
        }
        crate::subagent::child(self, session).map(|c| f(&c.fold.transcript))
    }
    fn is_session_live(&self, session: &str) -> bool {
        if let Some(c) = crate::subagent::child(self, session) {
            return c.stands == crate::subagent::Stands::Runs;
        }
        self.live && session == self.session_id()
    }
    /// Only a turn the window runs is busy. The view's own reading takes a chat ending on the person's message as
    /// waiting for the reply, so a turn that failed before any output, or a chat reopened after one, read as
    /// working for good.
    fn timeline_busy(&self, transcript: &Transcript) -> bool {
        if let Some(c) = crate::subagent::child(self, &transcript.session) {
            return c.stands == crate::subagent::Stands::Runs && transcript.busy();
        }
        self.live && transcript.busy()
    }
    /// A subagent's row opens its page (see [`crate::subagent`]).
    fn can_open_subagent(&self) -> bool {
        true
    }
    fn resolve_subagent<'a>(
        &'a self,
        _parent: &str,
        session: Option<&'a str>,
        _title: &str,
    ) -> Option<&'a str> {
        crate::subagent::opens(self, session)
    }
    fn open_subagent(
        &mut self,
        _parent: &str,
        child: &str,
        _title: &str,
        _agent: &str,
        tx: &mut Tx,
    ) {
        crate::subagent::show(self, child);
        tx.instant();
    }
    fn session_directory(&self, _session: &str) -> Option<&str> {
        Some(&self.cwd)
    }
    /// The compact timeline, except that what the agent writes between its calls stands on its own rows: it is
    /// written for the person to follow the work, and folded into the turn's group it would leave sight as soon as
    /// the next call starts.
    fn timeline_detail(&self) -> session_view::detail::Detail {
        use session_view::detail::{Activity, Category, Placement};
        let mut d = session_view::detail::Detail::default();
        d.set(
            Category::Commentary,
            Activity {
                placement: Placement::Separate,
                expanded: false,
            },
        );
        d
    }
    /// Text shows whole instead of being paced in; a headless capture asks for it, since its clock does not run.
    fn reduced_motion(&self) -> bool {
        std::env::args().any(|a| a == "--reduced-motion")
    }
    /// Copy lives in the row under the message, with going back and branching.
    fn user_menu(&self, _p: &Pal, _s: &str, _id: &str, _body: &str, _pending: bool) -> Option<El> {
        None
    }
    fn find_row_version(&self, row: &str) -> u64 {
        crate::find::row_version(self, row)
    }
    fn find_text_highlights(&self, p: &Pal, row: &str) -> Vec<rune::TextHighlight> {
        crate::find::text_highlights(self, p, row)
    }
    fn find_markdown_highlights(
        &self,
        p: &Pal,
        row: &str,
    ) -> Vec<(&[std::ops::Range<usize>], rune_kit::Highlight)> {
        crate::find::markdown_highlights(self, p, row)
    }
    fn find_row_hits(&self, row: &str) -> Option<(&[Vec<std::ops::Range<usize>>], Option<usize>)> {
        crate::find::row_hits(self, row)
    }
    fn on_timeline_selection_change(s: &mut Self, change: &rune::SelectionChange, tx: &mut Tx) {
        crate::quote::changed(s, change, tx);
    }
    /// A finished run lists the files it changed, each opening to its diff.
    fn turn_diffs(&self) -> bool {
        true
    }
    fn turn_diff(&self, session: &str, from: &str) -> session_view::turn_diff::State<'_> {
        match self.fold.diffs.get(from) {
            Some(files) if self.fold.transcript.session == session => {
                session_view::turn_diff::State::Ready(files)
            }
            _ => session_view::turn_diff::State::Loading,
        }
    }
    /// A changed file opens in the panel, where its diff has the panel's width rather than the card's row.
    fn turn_files_aside(&self) -> bool {
        true
    }
    fn open_turn_file(&mut self, session: &str, from: &str, path: &str, tx: &mut Tx) {
        crate::panel::turn_file::open(self, session, from, path);
        tx.instant();
    }
    fn reply_actions(&self, p: &Pal, session: &str, reply: &str) -> Vec<El> {
        crate::replies::view(self, p, session, reply)
    }
    fn reply_actions_version(&self, _reply: &str) -> u64 {
        crate::replies::version(self)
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
    fn message_footer(
        &self,
        p: &Pal,
        info: &session_view::timeline::MessageFooterInfo<'_>,
    ) -> Vec<El> {
        crate::trace::footer(self, p, info)
    }
    fn message_footer_version(&self) -> u64 {
        crate::trace::version(self)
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
        // A long paste folded into a token goes out whole.
        let typed = crate::compose::paste::unfolded(self, &self.edit)
            .trim()
            .to_owned();
        if typed.is_empty() && !crate::attach::holds(self) {
            return;
        }
        // While the chat's session is on its way, what is in the composer stays there.
        if self.live && self.opening {
            return;
        }
        let labels = crate::attach::take(self);
        let text = crate::attach::joined(&typed, labels);
        crate::compose::history::sent(self, &typed);
        // What was said was about the message before this one; sending says anew what goes wrong with this one.
        crate::alert::clear(self);
        self.steer.note = None;
        // During a turn the message is added to it, or held for its end.
        if self.live {
            crate::steer::send(self, text);
        } else {
            self.send(text);
        }
        self.edit = TextEdit::new("");
        self.edit.focused = true;
        tx.instant();
        // The message lands below whatever the person was reading: a timeline scrolled even a little way up
        // goes to its end and follows from there, so the message and the reply to it show.
        if let Some(session) = self.session.clone() {
            self.ends_mut().set_at_end(&session, true);
            tx.scroll_to_bottom_instant(format!("scroll-{session}"));
        }
    }
    fn composer_stop(&mut self, tx: &mut Tx) {
        if let Some(s) = self.session.clone() {
            self.ask(Ask::Cancel { session: s });
        }
        tx.instant();
    }
    // The window draws the composer's pictures itself, with its files and folders (see `crate::compose::chips`): the
    // composer's own row would open each picture alone, with no stepping to the next.
    fn composer_attachments(&self) -> &[Attachment] {
        &[]
    }
    fn composer_quote_chips(&self, p: &Pal) -> Vec<El> {
        crate::compose::chips::row(self, p)
    }
    fn composer_paste_attachment(&mut self, attachment: Attachment) -> bool {
        crate::attach::add(self, attachment)
    }
    fn composer_paste_files(&mut self, files: &[std::path::PathBuf]) -> bool {
        crate::attach::paste_files(self, files)
    }
    fn composer_pick_attachment(&mut self, tx: &mut Tx) {
        crate::compose::add::menu(tx);
    }
    fn composer_has_extra_payload(&self) -> bool {
        crate::attach::holds(self)
    }
    fn composer_on_change(&mut self, _tx: &mut Tx) {
        crate::suggest::changed(self);
    }
    fn composer_on_key(&mut self, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
        crate::compose::key(self, ev, tx)
    }
    fn composer_active_option(&self) -> Option<String> {
        crate::suggest::active(self)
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
        crate::steer::waiting(self, p)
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
        let _ = reply.send(RequestPermissionResponse::from(outcome));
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

/// The first line of a message, short enough for a chat's title.
fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(60) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::Host;
    use crate::agent::Incoming;
    use serde_json::json;

    fn opened(session: &str) -> Incoming {
        Incoming::Opened {
            session: session.into(),
            cwd: "/p".into(),
            state: json!({}),
        }
    }

    #[test]
    fn a_session_asked_for_before_the_window_moved_on_does_not_replace_the_chat_shown() {
        let mut s = Host::for_test("/p");
        // A Codezal chat is being opened.
        s.session = Some("z1".into());
        s.opening = true;
        // Another agent's session, asked for while its chat was shown, comes late.
        s.take_other("claude".into(), opened("c9"));
        // So does one of Codezal's own asked for before.
        s.take(opened("z0"));
        assert_eq!(s.session.as_deref(), Some("z1"));
        assert!(s.opening);
        // The other agent's failure is of the chat left, not of this one.
        s.take_other("claude".into(), Incoming::Failed("gone".into()));
        assert!(s.opening);
        s.take(opened("z1"));
        assert_eq!(s.session.as_deref(), Some("z1"));
        assert!(!s.opening);
    }

    #[test]
    fn a_turn_that_failed_before_any_output_does_not_read_as_working() {
        use session_view::TimelineHost;
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        s.fold = crate::fold::Fold::new("a");
        s.send("hello".into());
        assert!(s.run_state("a").is_running());
        s.take(Incoming::Ended {
            session: "a".into(),
            how: crate::fold::Ended::Failed("Authentication required".into()),
            usage: None,
            found: Vec::new(),
        });
        assert!(!s.run_state("a").is_running());
    }

    #[test]
    fn a_message_no_session_came_for_goes_back_to_the_composer_on_the_home_screen() {
        let mut s = Host::for_test("/p");
        s.chat_agent = Some("claude".into());
        s.queued = Some("hello".into());
        s.opening = true;
        s.take_other("claude".into(), Incoming::Failed("sign in first".into()));
        assert!(s.on_home());
        assert_eq!(s.edit.text, "hello");
        assert_eq!(
            s.alert.shown.as_ref().map(|a| a.why.as_str()),
            Some("sign in first"),
            "said above the composer, not in it"
        );

        // A new chat let go of while its message waited gives it back too.
        s.edit = rune::TextEdit::new("");
        s.queued = Some("again".into());
        s.opening = true;
        s.new_session();
        assert!(s.on_home());
        assert_eq!(s.edit.text, "again");
    }

    #[test]
    fn an_agent_started_to_learn_its_models_leaves_them_or_why_not() {
        let mut s = Host::for_test("/p");
        let prepared = |result| Incoming::Prepared {
            cwd: "/p".into(),
            result,
        };
        let options = json!({"configOptions": [{"id": "model", "type": "select", "currentValue": "pro",
            "options": [{"value": "pro", "name": "Pro"}, {"value": "flash", "name": "Flash"}]}]});
        s.take_probe("gemini".into(), prepared(Ok(("g1".into(), options))));
        assert_eq!(
            s.record.models.get("gemini").map(Vec::len),
            Some(2),
            "{:?}",
            s.models.unknown
        );
        assert!(s.models.unknown.is_empty());
        // One whose session names no models says so rather than being asked again.
        s.take_probe("codex".into(), prepared(Ok(("x1".into(), json!({})))));
        assert_eq!(
            s.models.unknown.get("codex").map(String::as_str),
            Some(crate::words::offers_no_models())
        );
        s.take_probe("claude".into(), prepared(Err("sign in first".into())));
        assert_eq!(
            s.models.unknown.get("claude").map(String::as_str),
            Some("sign in first")
        );
    }

    #[test]
    fn a_title_is_its_first_line_cut_short() {
        assert_eq!(
            super::first_line("\n  Fix the build \nmore"),
            "Fix the build"
        );
        let long = "é".repeat(70);
        assert_eq!(super::first_line(&long).chars().count(), 61);
    }
}
