//! State and input handling.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use codezal_client::{AcpClient, Event};
use codezal_protocol::{
    method, ContentBlock, PermissionOption, PermissionOutcome, PlanEntry, QuestionRequest,
    QuestionResponse, RequestPermissionRequest, RequestPermissionResponse, RpcError, SessionUpdate,
    ToolCallContent, ToolCallStatus, ToolKind,
};
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event as TermEvent, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, KeyboardEnhancementFlags, MouseButton, MouseEventKind,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::layout::{Position, Rect};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use crate::keys::Action;
use crate::stream::{Pending, FRAME};
use crate::view::Target;

/// Shortest time between two frames: about 60 a second.
const MIN_FRAME: std::time::Duration = std::time::Duration::from_millis(16);
use crate::Options;

mod add_provider;
mod agents;
mod background;
mod commands;
mod composer;
mod context_limit;
mod entries;
mod events;
mod foreign;
mod input;
mod layers;
pub(crate) mod permission;
mod pickers;
mod search;
mod session;
mod shell;
mod status;
mod subagents;
mod update;
mod wake;
mod worktree;

pub use commands::start_line;
use composer::Composer;
pub use entries::{Entry, SubCall};
pub use layers::{Page, Top};
pub use pickers::model_label;

use entries::{
    entries_from, is_news, looks_only, parent_call, short_title, subagent_meta, update_diff,
    update_text,
};
use events::{tool_about, tool_detail};
use session::{back_to, session_left};

/// A subagent's work as its own transcript. It is read again from the agent as the subagent goes on, since only
/// its calls, not its text, reach the session's updates.
pub struct SubView {
    /// The `subagent` call in the transcript whose work this is.
    pub call: String,
    /// The session it was opened in: opening another closes the view.
    session: Option<String>,
    pub title: String,
    pub entries: Vec<Entry>,
    /// Shown while there is nothing to show: that it is being read, or why it could not be.
    pub note: Option<String>,
    /// A read is on its way; `again` asks for one more once it comes, as the subagent went on meanwhile.
    fetching: bool,
    again: bool,
}

/// Text being selected with the mouse, in screen cells: where the drag started and where it is now.
#[derive(Clone, Copy)]
pub struct Selection {
    pub anchor: Position,
    pub head: Position,
    /// Set when the button is released after a drag; the next frame copies the cells it covers.
    pub copy: bool,
}

/// How long the note that text was copied stays on screen.
const FLASH: Duration = Duration::from_secs(2);

pub struct Permission {
    pub request: RequestPermissionRequest,
    reply: oneshot::Sender<RequestPermissionResponse>,
    /// The answer ↑ and ↓ have moved to, among `choices()`; Enter gives it.
    pub selected: usize,
}

/// The model's questions waiting for the person, and what they answered so far.
pub struct Asked {
    pub request: QuestionRequest,
    pub form: crate::question::Form,
    reply: oneshot::Sender<QuestionResponse>,
}

/// Where the session's turn is. One at a time: going back is refused while a turn runs, and nothing is sent
/// while going back, as the agent would refuse it and the message would be lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Idle,
    /// A prompt is on its way and the agent is answering it.
    Running,
    /// A rewind or redo is waiting for its answer.
    GoingBack,
}

/// Results of requests that run in the background.
enum Done {
    Prompt(Result<Value, RpcError>),
    /// The answer to adding a message to the running turn, with the message and its place in the transcript.
    Steer(String, usize, Result<Value, RpcError>),
    /// A session opened, or failed to.
    Loaded {
        id: String,
        r: Result<Value, RpcError>,
        /// Why it could not be put in the mode the one before was in.
        mode_error: Option<String>,
        /// The session left, to go back to if this one did not open.
        back: Option<Previous>,
        /// The chat's worktree it was opened in, rather than the folder the TUI started in.
        worktree: Option<String>,
    },
    /// Sessions for the picker, for the list it asked for.
    Listed(crate::picker::Listing, Result<Value, RpcError>),
    Deleted(String, Result<Value, RpcError>),
    /// A session put in the archive or taken out, which leaves the list it was in either way.
    Archived(String, crate::picker::Listing, Result<Value, RpcError>),
    /// Models of the connected providers, or of the one named.
    Models(Option<String>, Result<Value, RpcError>),
    Providers(Result<Value, RpcError>),
    /// The answer to a key typed for a provider.
    LoggedIn(String, Result<Value, RpcError>),
    /// `/providers` › Other: the provider was added, or why not.
    Added(Result<Value, RpcError>),
    LoggedOut(String, Result<Value, RpcError>),
    /// A provider added here was removed, or could not be.
    Removed(String, Result<Value, RpcError>),
    /// The messages of the session that can be gone back to.
    Checkpoints(Result<Value, RpcError>),
    /// A subagent's work so far, for the call it was asked for.
    History(String, Result<Value, RpcError>),
    /// The answer to stopping one subagent, or one background command.
    Stopped(Result<Value, RpcError>),
    /// The background commands of a session.
    Jobs(String, Result<Value, RpcError>),
    /// The answer to going back (`true`) or to redoing (`false`).
    Rewound(bool, Result<Value, RpcError>),
    /// The answer to branching the conversation.
    Forked(Result<Value, RpcError>),
    /// The sessions of every folder, for the list of this conversation's branches.
    Branches(Result<Value, RpcError>),
    /// The files and folders of the working folder, for `@`.
    Files(Vec<String>),
    /// What Ctrl+V found on the clipboard.
    Clipboard(Result<crate::images::Clip, String>),
    /// A `!command` of the user's ended.
    Shell(shell::ShellDone),
    /// What `/diff` found.
    Diff(crate::gitdiff::Found),
    /// What `/status` asked the agent of the session, for that session.
    Status(String, Result<Value, RpcError>),
    /// What a look for a newer release found, and whether it was a later one than the look at the start.
    Newer(crate::Update, bool),
    /// What `/update` came to.
    Updated(Result<crate::Update, String>),
    /// An agent started for a switch, with its log, or why it did not start.
    Started(codezal_client::Launch, std::path::PathBuf, agents::Started),
}

/// How soon a second Esc on an empty input must follow the first to open the list to go back.
const DOUBLE_ESC: std::time::Duration = std::time::Duration::from_millis(600);

/// What the transcript showed of a session left for another.
struct Previous {
    id: String,
    entries: Vec<Entry>,
    title: Option<String>,
}

pub struct App {
    /// The agent as it described itself when it started: what it offers decides what the TUI shows.
    pub(crate) peer: codezal_client::Peer,
    pub client: Arc<AcpClient>,
    /// The agents `/providers` switches between, and the one in use.
    pub(crate) agent: agents::Agents,
    /// Commands the agent offers (`/skill:<name>`, `/mcp:<server>:<prompt>`), with their descriptions. Each
    /// session the agent opens announces its own, which replace these.
    pub commands: Vec<crate::slash::AgentCommand>,
    pub cwd: String,
    /// Whether new chats get a worktree of their own, and the folder they start in.
    pub(crate) worktrees: worktree::Worktrees,
    pub session: Option<String>,
    pub title: Option<String>,
    pub entries: Vec<Entry>,
    /// Answer text received during a turn and not drawn yet.
    pending: Option<Pending>,
    pub draw_cache: std::cell::RefCell<crate::view::DrawCache>,
    /// What fills the screen under the pickers: the transcript, a subagent's work or a background command's
    /// output, the last two until Esc.
    pub page: Page,
    pub sub_cache: std::cell::RefCell<crate::view::DrawCache>,
    /// Lines scrolled up from the bottom of the subagent's work, and its rows when last drawn.
    pub sub_scroll: std::cell::Cell<usize>,
    pub sub_rows: std::cell::Cell<usize>,
    /// The background commands of `jobs_of`, as last listed; a list is on its way while `jobs_asked`.
    pub jobs: Vec<codezal_protocol::Job>,
    /// The alarm the model set, as last listed with the commands.
    pub alarm: Option<crate::jobs::Alarm>,
    jobs_of: Option<String>,
    jobs_asked: bool,
    /// Seconds counted while something is watched, to list the commands every other one.
    ticks: u64,
    /// For each row of the transcript on screen, what a click there does.
    pub targets: std::cell::RefCell<Vec<Option<crate::view::Target>>>,
    /// The groups opened with a click, by key.
    pub open: HashSet<String>,
    /// A group just opened or closed and the screen row it was clicked on, which the next frame keeps it on.
    pub hold: std::cell::RefCell<Option<(String, usize)>>,
    /// Tool output shown whole instead of its first or last lines (Ctrl+O).
    pub expand_tools: bool,
    /// Thoughts shown whole instead of on one line each (Ctrl+T), kept in `prefs` for the next start.
    pub show_thoughts: bool,
    /// The file the TUI keeps its own choices in.
    prefs: std::path::PathBuf,
    /// What became of a newer release, told of under the banner.
    newer: Option<String>,
    /// Looks for a newer release and installs it, for `/update`.
    update_now: Arc<dyn Fn() -> crate::UpdateFuture + Send + Sync>,
    /// `/update` is looking or installing, or a newer one was installed already: nothing to start again.
    updating: Option<update::Updating>,
    /// When each running tool call started.
    tool_started: HashMap<String, Instant>,
    /// How long each turn of this TUI ran, by its message's place in `entries`; a session read back has none.
    pub turn_took: HashMap<usize, Duration>,
    /// The running turn's messages, the first and any sent while it ran, and when each was sent.
    turn_from: Vec<(usize, Instant)>,
    /// Characters of answer and thought the model wrote in the running turn, which the line over the input counts
    /// as tokens.
    pub turn_out: usize,
    /// Tokens sent and received over the session's turns in this TUI.
    pub tokens: (u64, u64),
    /// Of the tokens sent, those read from the provider's prompt cache, once a provider has reported any.
    pub cache_read: Option<u64>,
    /// The git branch of the working folder, if it is in a repository.
    pub branch: Option<String>,
    /// The input line: its text and cursor, its pastes and pictures, the messages typed before, and the
    /// list of commands or files over it.
    pub composer: Composer,
    /// The message of the running turn and its place in the transcript, to put back in the input if the agent
    /// refuses it.
    sent: Option<(String, usize)>,
    pub turn: Turn,
    /// Messages to send once the running turn ends, oldest first (Tab during a turn).
    pub queued: Vec<String>,
    /// The session the agent said has news while a turn ran or was going back, for a turn when that ends.
    wake_pending: Option<String>,
    pub permission: Option<Permission>,
    /// The model's questions while they wait for answers.
    pub question: Option<Asked>,
    /// Ctrl+R's search through the messages typed before, while it is open.
    pub search: Option<search::Search>,
    /// A `!command` of the user's while it runs.
    shell: Option<shell::ShellRun>,
    /// What the user's commands printed, for the model with the next message.
    shell_context: Vec<String>,
    /// Ctrl+G asked for the message to be written in the user's editor; the main loop opens it.
    pub edit_requested: bool,
    /// Lines scrolled up from the bottom of the transcript.
    pub scroll_up: std::cell::Cell<usize>,
    /// Rows in the transcript when it was last drawn, to keep your place when text arrives below it.
    pub drawn_rows: std::cell::Cell<usize>,
    pub mode: String,
    /// The mode the session was in before plan mode, offered first for carrying the plan out.
    before_plan: Option<String>,
    pub model: String,
    /// How hard the model thinks in this session, as the agent's `thinking` option says; `default` leaves it to
    /// the config or the model.
    pub thinking: String,
    /// The thinking levels the agent offers: the value to send and the name to show.
    thinkings: Vec<(String, String)>,
    pub context: Option<(u64, u64)>,
    /// What the session has cost so far, as the agent reports it; none while no model with a known price was used.
    pub cost: Option<codezal_protocol::Cost>,
    /// The instruction files the session's system prompt holds, as the agent listed them when it opened it.
    instruction_files: Vec<String>,
    /// How the session's MCP servers came up, as the agent said when it opened it.
    mcp_servers: Vec<status::McpServer>,
    pub selection: Option<Selection>,
    /// List rows the picker had room for when last drawn: what PgUp and PgDn move.
    pub picker_rows: std::cell::Cell<usize>,
    /// When Esc was last pressed on an empty input: a second one soon after opens the list to go back.
    last_esc: Option<tokio::time::Instant>,
    /// Where the transcript was last drawn, so a drag starts only on it.
    pub transcript: std::cell::Cell<Rect>,
    /// Where the "Jump to latest" bar was last drawn, if it was, so a click on it goes to the latest.
    pub latest: std::cell::Cell<Option<Rect>>,
    /// Where the running turn's plan is drawn under the input's activity line, for a click to open or close it.
    pub plan_bar: std::cell::Cell<Option<Rect>>,
    /// The running turn's plan shown step by step rather than on one line.
    pub plan_open: bool,
    /// Text a frame took from the screen to put on the clipboard.
    pub copied: std::cell::RefCell<Option<String>>,
    /// A short note in the input's border, and when it goes away.
    pub flash: Option<(String, tokio::time::Instant)>,
    /// Models the agent offers, from its `configOptions`: the value to send and the name to show.
    pub models: Vec<(String, String)>,
    /// Modes the agent offers, from its `availableModes`: id, name and what the mode does.
    modes: Vec<(String, String, String)>,
    /// The last list of providers the agent sent, for the names and variables the key field shows.
    providers: Vec<Value>,
    /// Where the agent keeps typed keys.
    auth_file: Option<String>,
    /// Open pickers, the one on screen last.
    pub picker: Vec<crate::picker::Screen>,
    quit: bool,
    /// Set when the agent's output ended; the UI then exits and says where the agent's log is.
    agent_gone: bool,
    /// Notices that codezal waits for the person, and whether the terminal has focus.
    notifier: crate::notify::Notifier,
    done_tx: mpsc::UnboundedSender<Done>,
}

pub async fn run(mut opts: Options) -> Result<()> {
    // Asked first, before anything reads the keyboard: the terminal's answers arrive with the keys, and keys typed
    // while the agent starts are kept rather than read as answers.
    let answers = crate::term::ask();
    // Read once the terminal has said what its background is, which `auto` goes by.
    let (notices, notify) = settings(&opts.tui);
    crate::highlight::warm();
    let (client, mut events, fell_back) = match agents::start_first(&mut opts).await {
        Ok(started) => started,
        Err(e) => {
            // The asking left raw mode on; the screen was never taken.
            let _ = ratatui::crossterm::terminal::disable_raw_mode();
            return Err(e);
        }
    };
    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    let history = crate::history::History::load(opts.home.join("prompt-history.jsonl"));
    let images = crate::images::Images::after(history.entries().iter().map(String::as_str));
    let peer = client.peer().cloned().unwrap_or_default();
    let mut app = App {
        peer,
        client,
        agent: agents::Agents::new(&opts),
        cwd: opts.cwd.display().to_string(),
        worktrees: worktree::Worktrees::new(opts.home.clone(), &opts.cwd.display().to_string()),
        session: None,
        title: None,
        entries: vec![Entry::Banner(None)],
        pending: None,
        draw_cache: Default::default(),
        page: Page::Transcript,
        jobs: Vec::new(),
        alarm: None,
        jobs_of: None,
        jobs_asked: false,
        ticks: 0,
        sub_cache: Default::default(),
        sub_scroll: Default::default(),
        sub_rows: Default::default(),
        targets: Default::default(),
        open: HashSet::new(),
        hold: Default::default(),
        expand_tools: false,
        show_thoughts: crate::prefs::Prefs::load(&opts.home.join("tui.json")).show_thoughts,
        prefs: opts.home.join("tui.json"),
        newer: None,
        update_now: opts.update_now.clone(),
        updating: None,
        tool_started: HashMap::new(),
        turn_took: HashMap::new(),
        turn_from: Vec::new(),
        turn_out: 0,
        tokens: (0, 0),
        cache_read: None,
        branch: git_branch(&opts.cwd),
        composer: Composer::new(history, images),
        sent: None,
        turn: Turn::Idle,
        permission: None,
        question: None,
        search: None,
        shell: None,
        shell_context: Vec::new(),
        edit_requested: false,
        scroll_up: Default::default(),
        drawn_rows: Default::default(),
        mode: String::new(),
        before_plan: None,
        modes: Vec::new(),
        model: opts.model.clone().unwrap_or_default(),
        thinking: String::new(),
        thinkings: Vec::new(),
        context: None,
        cost: None,
        instruction_files: Vec::new(),
        mcp_servers: Vec::new(),
        selection: None,
        picker_rows: std::cell::Cell::new(8),
        transcript: Default::default(),
        latest: Default::default(),
        plan_bar: Default::default(),
        plan_open: false,
        copied: Default::default(),
        flash: None,
        last_esc: None,
        queued: Vec::new(),
        wake_pending: None,
        commands: Vec::new(),
        models: Vec::new(),
        providers: Vec::new(),
        auth_file: None,
        picker: Vec::new(),
        quit: false,
        agent_gone: false,
        notifier: crate::notify::Notifier::new(notify, &|k| std::env::var(k).ok()),
        done_tx,
    };
    match &opts.resume {
        Some(id) => app.load(id.clone()),
        None => {
            app.new_session().await;
        }
    }
    for n in notices.into_iter().chain(fell_back) {
        app.error(n);
    }

    if let Some(look) = opts.newer.clone() {
        tokio::spawn(update::keep_looking(look, app.done_tx.clone()));
    }

    let typed = crate::term::typed_early();
    if !typed.is_empty() {
        app.insert_str(&typed);
    }

    let (key_tx, mut keys) = mpsc::unbounded_channel();
    // crossterm's reads block; they run on their own thread for the life of the process, paused while the user's
    // editor has the terminal.
    let gate = Arc::new(crate::editor::Gate::default());
    let reader = gate.clone();
    std::thread::spawn(move || reader.read(|ev| key_tx.send(ev).is_ok()));

    let mut frames = tokio::time::interval(FRAME);
    frames.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // A working subagent's row counts its seconds.
    let mut seconds = tokio::time::interval(Duration::from_secs(1));
    seconds.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // While a turn runs, the line over the input turns its mark and counts its time, so it never looks stuck.
    let mut spin = tokio::time::interval(crate::view::SPIN_EVERY);
    spin.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut terminal = ratatui::init();
    // The wheel scrolls the transcript. Capturing the mouse takes over the terminal's own selection, so the TUI
    // selects and copies what you drag over itself; most terminals still select with Shift (or Option) held.
    // A paste arrives whole, so its newlines do not send the message and a key pasted into the key field
    // reaches only that field. The terminal reports losing and gaining focus, which tells whether a notice that
    // codezal waits is worth sending.
    let _ = ratatui::crossterm::execute!(
        std::io::stdout(),
        EnableMouseCapture,
        EnableBracketedPaste,
        EnableFocusChange
    );
    // A terminal speaking the kitty keyboard protocol tells Shift+Enter from Enter once asked to. Asked on the
    // alternate screen, which keeps its own setting, and put back before leaving it.
    if answers.keyboard {
        let _ = ratatui::crossterm::execute!(
            std::io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
    // ratatui's own panic hook restores the screen but not these modes; left on, the shell would get escape
    // codes for every click, around every paste and on every change of focus until `reset`.
    let restore_screen = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if answers.keyboard {
            let _ = ratatui::crossterm::execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
        }
        let _ = ratatui::crossterm::execute!(
            std::io::stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            DisableFocusChange
        );
        restore_screen(info);
    }));
    // Frames are drawn at most every MIN_FRAME. A fast stream sends many small updates; all that arrive between
    // two frames are applied first and drawn once. Keys are drawn at once, so typing never waits for a frame.
    let mut last_draw: Option<tokio::time::Instant> = None;
    let mut dirty = true;
    let mut urgent = false;
    let result = async {
        loop {
            let due = last_draw.map(|t| t + MIN_FRAME);
            if dirty && (urgent || due.is_none_or(|d| d <= tokio::time::Instant::now())) {
                terminal.draw(|f| {
                    crate::view::draw(f, &app);
                    crate::theme::current().paint_text(f.buffer_mut());
                    crate::term::fit(f.buffer_mut(), crate::term::depth());
                })?;
                last_draw = Some(tokio::time::Instant::now());
                dirty = false;
                urgent = false;
                let copied = app.copied.get_mut().take();
                if let Some(text) = copied {
                    app.copy(&text);
                    dirty = true;
                }
                // Written once the frame is out, so it never lands inside the frame's own sequences.
                if let Some(seq) = app.notifier.take() {
                    use std::io::Write;
                    let mut out = std::io::stdout();
                    let _ = out.write_all(seq.as_bytes());
                    let _ = out.flush();
                }
            }
            let flash_end = app.flash.as_ref().map(|(_, end)| *end);
            let wake = due.unwrap_or_else(tokio::time::Instant::now);
            tokio::select! {
                Some(ev) = keys.recv() => {
                    // A fast wheel sends dozens of events a second: all that are waiting are applied and drawn
                    // once. Keys are drawn at once so typing never waits; wheel events wait for the next frame.
                    let mut next = Some(ev);
                    while let Some(ev) = next {
                        urgent |= matches!(ev, TermEvent::Key(_));
                        app.on_term(ev).await;
                        next = keys.try_recv().ok();
                    }
                    if std::mem::take(&mut app.edit_requested) {
                        gate.pause().await;
                        let _ = ratatui::crossterm::execute!(
                            std::io::stdout(),
                            DisableMouseCapture,
                            DisableBracketedPaste,
                            DisableFocusChange
                        );
                        if answers.keyboard {
                            let _ = ratatui::crossterm::execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
                        }
                        ratatui::restore();
                        let text = app.composer.pastes.expand(&app.composer.input);
                        let edited = tokio::task::spawn_blocking(move || crate::editor::edit(&text))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                        let _ = ratatui::crossterm::terminal::enable_raw_mode();
                        let _ = ratatui::crossterm::execute!(
                            std::io::stdout(),
                            ratatui::crossterm::terminal::EnterAlternateScreen,
                            EnableMouseCapture,
                            EnableBracketedPaste,
                            EnableFocusChange
                        );
                        if answers.keyboard {
                            let _ = ratatui::crossterm::execute!(
                                std::io::stdout(),
                                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
                            );
                        }
                        let _ = terminal.clear();
                        gate.resume();
                        match edited {
                            Ok(text) => {
                                app.composer.set(text);
                                app.edited();
                            }
                            Err(e) => app.error(e),
                        }
                    }
                }
                ev = events.recv() => match ev {
                    Some(ev) => {
                        app.on_agent(ev);
                        while let Ok(ev) = events.try_recv() {
                            app.on_agent(ev);
                        }
                    }
                    None => {
                        app.agent_gone = true;
                        break;
                    }
                },
                Some(d) = done_rx.recv() => {
                    // What the agent sent before answering is read first: a turn's last words come before its end.
                    while let Ok(ev) = events.try_recv() {
                        app.on_agent(ev);
                    }
                    match d {
                        // The next agent's messages are read from here on, before the old one is stopped: the end
                        // of the old one's would otherwise read as the agent gone.
                        Done::Started(launch, log, Ok((client, next))) if app.can_switch() => {
                            events = next;
                            let old = app.switched(launch, log, client).await;
                            tokio::spawn(async move { old.shutdown().await });
                        }
                        Done::Started(_, _, Ok((client, _))) => {
                            tokio::spawn(async move { client.shutdown().await });
                            app.not_switched("a turn started meanwhile; choose it again when it ends".into());
                        }
                        Done::Started(_, _, Err(why)) => app.not_switched(why),
                        d => app.on_done(d),
                    }
                }
                _ = frames.tick(), if app.pending.is_some() => app.show_pending(),
                _ = seconds.tick(), if app.subagent_working() || app.watching_jobs() => app.on_second(),
                _ = spin.tick(), if app.busy() => {}
                _ = tokio::time::sleep_until(wake), if dirty => continue,
                _ = tokio::time::sleep_until(flash_end.unwrap_or(wake)), if flash_end.is_some() => {
                    app.flash = None;
                }
            }
            dirty = true;
            app.tidy_view();
            if app.quit || app.agent_gone {
                break;
            }
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    if answers.keyboard {
        let _ = ratatui::crossterm::execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = ratatui::crossterm::execute!(
        std::io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste,
        DisableFocusChange
    );
    ratatui::restore();
    // The agent in use now, which a switch may have changed.
    if let Some(s) = &app.session {
        if app.busy() {
            app.client.cancel(s);
        }
    }
    app.client.shutdown().await;
    // Once the agent is stopped nothing works in the chat's worktree any more: one that changed nothing goes.
    if let Some(note) = app.worktree_at_exit() {
        println!("{note}");
    }
    if app.agent_gone {
        anyhow::bail!(
            "the agent stopped unexpectedly; its log is {}",
            app.agent.log.display()
        );
    }
    result
}

/// Reads the config file's `tui` object and puts its theme and keys in place for the run; returns what could not
/// be read, each a line for the transcript, and when to notify. A mistake there costs the setting it is in, not
/// the start: the UI is how the config file gets fixed.
fn settings(tui: &Value) -> (Vec<String>, crate::notify::Settings) {
    let mut problems = Vec::new();
    let none = serde_json::Map::new();
    let o = match tui {
        Value::Null => &none,
        Value::Object(o) => o,
        other => {
            problems.push(format!(
                "`tui` in the config file is {other}; it is an object with `theme`, `keys` and `notifications`"
            ));
            &none
        }
    };
    for key in o.keys() {
        if !matches!(key.as_str(), "theme" | "keys" | "notifications") {
            problems.push(format!(
                "`tui`: unknown setting `{key}`; use theme, keys or notifications"
            ));
        }
    }
    crate::theme::install(crate::theme::Theme::read(
        o.get("theme"),
        crate::theme::light_background,
        &mut problems,
    ));
    crate::keys::install(crate::keys::Keymap::read(o.get("keys"), &mut problems));
    let notify = crate::notify::Settings::read(o.get("notifications"), &mut problems);
    (problems, notify)
}

/// The branch checked out in the repository holding `dir`, or the short commit when none is.
pub fn git_branch(dir: &std::path::Path) -> Option<String> {
    let mut d = Some(dir);
    while let Some(here) = d {
        let git = here.join(".git");
        let git_dir = if git.is_dir() {
            git
        } else if let Ok(s) = std::fs::read_to_string(&git) {
            // A worktree or submodule: `.git` is a file naming the real folder.
            let p = std::path::PathBuf::from(s.strip_prefix("gitdir:")?.trim());
            if p.is_absolute() {
                p
            } else {
                here.join(p)
            }
        } else {
            d = here.parent();
            continue;
        };
        let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
        let head = head.trim();
        return Some(match head.strip_prefix("ref: refs/heads/") {
            Some(b) => b.to_string(),
            None => head.chars().take(7).collect(),
        });
    }
    None
}

/// The agent's plan mode: the model proposes a plan and changes nothing, and the TUI then offers to carry it out.
const PLAN: &str = "plan";

/// JSON-RPC's code for a request the agent refuses as it stands.
const INVALID_PARAMS: i64 = -32602;

fn error_text(e: &RpcError) -> String {
    match e
        .data
        .as_ref()
        .and_then(|d| d.get("details"))
        .and_then(Value::as_str)
    {
        Some(d) => format!("{}: {d}", e.message),
        None => e.message.clone(),
    }
}

impl App {
    /// Ctrl+T: thoughts whole, or on one line each. Thoughts turned one by one with a click go back to the rest,
    /// and the choice is kept for the next start.
    fn toggle_thoughts(&mut self) {
        self.show_thoughts = !self.show_thoughts;
        self.open.retain(|k| !k.starts_with("thought:"));
        let saved = crate::prefs::Prefs {
            show_thoughts: self.show_thoughts,
        }
        .save(&self.prefs);
        let note = match (self.show_thoughts, saved) {
            (_, Err(e)) => format!("could not keep the choice: {e}"),
            (true, Ok(())) => "thoughts shown whole".into(),
            (false, Ok(())) => "thoughts on one line".into(),
        };
        self.flash = Some((note, tokio::time::Instant::now() + FLASH));
    }

    /// The banner a transcript starts with.
    fn banner(&self) -> Entry {
        Entry::Banner(self.newer.clone())
    }

    fn info(&mut self, s: impl Into<String>) {
        self.entries.push(Entry::Info(s.into()));
    }

    fn error(&mut self, s: impl Into<String>) {
        self.entries.push(Entry::Error(s.into()));
    }

    /// Tells the person that codezal waits for them, if they are likely looking elsewhere. Whatever stops the
    /// agent until they answer calls this as it opens: a turn's end, a permission request, a question.
    pub(super) fn notify(&mut self, reason: crate::notify::Reason) {
        let path = std::path::Path::new(&self.cwd);
        let place = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.cwd.clone());
        self.notifier.notify(reason, &place);
    }

    fn on_done(&mut self, d: Done) {
        match d {
            Done::Shell(d) => self.shell_done(d),
            Done::Diff(found) => self.diff_found(found),
            Done::Status(session, r) => self.status_answered(session, r),
            Done::Newer(found, later) => self.found_newer(&found, later),
            Done::Updated(r) => self.updated(r),
            // Taken by the main loop, which reads the started agent's messages.
            Done::Started(..) => {}
            Done::Prompt(r) => {
                // A wake that found no news left (a turn took it meanwhile) did nothing: it leaves no time, notice
                // or notification behind.
                if r.as_ref()
                    .is_ok_and(|v| v.pointer("/_meta/codezal/woke") == Some(&Value::Bool(false)))
                {
                    self.turn_from.clear();
                    self.turn_ended();
                    self.after_turn(false);
                    return;
                }
                // The answer's text still being let out is drawn whole: what is decided from it below (whether a
                // plan was given) reads all of it.
                self.flush_pending();
                self.turn_ended();
                if let Ok(v) = &r {
                    self.tokens.0 += v
                        .pointer("/usage/inputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    self.tokens.1 += v
                        .pointer("/usage/outputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    if let Some(r) = v.pointer("/usage/cachedReadTokens").and_then(Value::as_u64) {
                        *self.cache_read.get_or_insert(0) += r;
                    }
                }
                // A turn may have switched branches.
                self.branch = git_branch(std::path::Path::new(&self.cwd));
                // A request the turn left waiting is dismissed with it.
                if let Some(p) = self.permission.take() {
                    drop(p);
                }
                self.question = None;
                let stopped = match &r {
                    Ok(v) => v.get("stopReason").and_then(Value::as_str) == Some("cancelled"),
                    Err(_) => true,
                };
                // What to tell a person who is away; nothing when they stopped the turn themselves.
                let reason = match &r {
                    Ok(v) => match v.get("stopReason").and_then(Value::as_str) {
                        Some("end_turn") | None => Some(crate::notify::Reason::TurnFinished),
                        Some("cancelled") => None,
                        Some(other) => Some(crate::notify::Reason::TurnStopped(other.to_string())),
                    },
                    Err(_) => Some(crate::notify::Reason::TurnFailed),
                };
                let sent = self.sent.take();
                if let (Err(e), Some((text, at))) = (&r, sent) {
                    if e.code == INVALID_PARAMS {
                        self.refused(text, at);
                    }
                }
                match r {
                    Ok(v) => match v.get("stopReason").and_then(Value::as_str) {
                        Some("end_turn") | None => {}
                        Some("cancelled") => self.info("stopped"),
                        Some(other) => self.info(format!("the turn stopped: {other}")),
                    },
                    Err(e) => self.error(self.failure_text(&e)),
                }
                self.after_turn(stopped);
                // A plan proposed and nothing sent after it: ask whether to carry it out.
                if !stopped && !self.busy() && self.plan_proposed() {
                    self.offer_plan();
                }
                // A queued message keeps the agent working; otherwise it waits for the person. After a plan offer
                // this is the same wait, which the offer has already told of.
                if let Some(reason) = reason.filter(|_| !self.busy()) {
                    self.notify(reason);
                }
            }
            Done::Steer(text, at, r) => {
                if let Err(e) = r {
                    self.steer_failed(text, at, &e);
                }
            }
            Done::Loaded {
                id,
                r,
                mode_error,
                back,
                worktree,
            } => match r {
                Ok(v) => {
                    if let Some(dir) = worktree {
                        self.branch = git_branch(std::path::Path::new(&dir));
                        self.cwd = dir;
                    }
                    self.apply_state(&v);
                    self.info(format!("session {id}"));
                    if let Some(e) = mode_error {
                        self.error(format!("this session is in mode {}, {e}", self.mode));
                    }
                }
                Err(e) => {
                    let why = format!("cannot open {id}: {}", error_text(&e));
                    match back_to(back, &id, self.session.as_deref()) {
                        Some(p) => {
                            self.session = Some(p.id);
                            self.entries = p.entries;
                            self.title = p.title;
                            self.error(format!("{why}; back in the session before"));
                        }
                        None => {
                            if self.session.as_deref() == Some(id.as_str()) {
                                self.session = None;
                            }
                            self.error(why);
                        }
                    }
                }
            },
            Done::Checkpoints(r) => {
                let Some(top) = self.picker.last_mut().filter(|t| {
                    matches!(
                        t.kind,
                        crate::picker::Kind::Rewind | crate::picker::Kind::Branch
                    )
                }) else {
                    return;
                };
                match r {
                    Ok(v) => {
                        let mut rows = Self::checkpoint_rows(&v);
                        // A branch never takes the files anywhere, so whether they could go back says nothing.
                        if top.kind == crate::picker::Kind::Branch {
                            rows.iter_mut().for_each(|r| r.detail.clear());
                        }
                        top.set_rows(rows);
                    }
                    Err(e) => {
                        top.loading = false;
                        top.note = Some(error_text(&e));
                    }
                }
            }
            Done::History(call, r) => self.history_read(call, r),
            Done::Stopped(r) => {
                if let Err(e) = r {
                    let note = format!("cannot stop it: {}", error_text(&e));
                    self.flash = Some((note, tokio::time::Instant::now() + FLASH));
                }
                self.fetch_jobs();
            }
            Done::Jobs(session, r) => self.jobs_listed(session, r),
            Done::Files(files) => self.composer.files = Some(files),
            Done::Clipboard(clip) => match clip {
                Ok(crate::images::Clip::Picture(png)) => {
                    let label = self.composer.images.add("image/png".into(), png);
                    self.insert_str(&label);
                }
                Ok(crate::images::Clip::Text(text)) => self.paste(&text),
                Ok(crate::images::Clip::Nothing) => self.info("the clipboard holds no picture"),
                Err(e) => self.error(format!("cannot read the clipboard: {e}")),
            },
            Done::Rewound(back, r) => {
                self.went_back();
                self.rewound(back, r);
            }
            Done::Forked(r) => self.forked(r),
            Done::Branches(r) => {
                let Some(top) = self
                    .picker
                    .last_mut()
                    .filter(|t| t.kind == crate::picker::Kind::Branches)
                else {
                    return;
                };
                match r {
                    Ok(v) => {
                        let rows = self
                            .session
                            .as_deref()
                            .map(|sid| pickers::branch_rows(&v, sid, chrono::Local::now()))
                            .unwrap_or_default();
                        if rows.len() < 2 {
                            top.loading = false;
                            top.note = Some("no branches yet · /branch opens one".into());
                        }
                        top.set_rows(rows);
                    }
                    Err(e) => {
                        top.loading = false;
                        top.note = Some(error_text(&e));
                    }
                }
            }
            Done::Listed(list, r) => {
                let rows = r.as_ref().ok().map(|v| self.session_rows(v, list));
                // The answer is for the picker on screen only if it still lists the same sessions.
                let Some(top) = self
                    .picker
                    .last_mut()
                    .filter(|t| t.kind == crate::picker::Kind::Sessions { list })
                else {
                    return;
                };
                match (rows, r) {
                    (Some(rows), _) => top.set_rows(rows),
                    (None, Err(e)) => {
                        top.loading = false;
                        top.note = Some(error_text(&e));
                    }
                    (None, Ok(_)) => top.loading = false,
                }
            }
            Done::Deleted(id, r) => self.drop_session_row(id, r, None),
            Done::Archived(id, list, r) => self.drop_session_row(id, r, Some(list)),
            Done::Models(provider, r) => {
                let answer = r.as_ref().ok().map(|v| self.model_rows(v));
                // The list may be under another picker by now (Tab went on to the providers).
                let Some(top) = self
                    .picker
                    .iter_mut()
                    .rev()
                    .find(|t| t.kind == crate::picker::Kind::Model && t.provider == provider)
                else {
                    return;
                };
                top.loading = false;
                top.info = None;
                match (answer, r) {
                    (Some((rows, problems)), _) => {
                        top.replace_rows(rows);
                        if !problems.is_empty() {
                            top.note = Some(problems.join(" · "));
                        }
                    }
                    (None, Err(e)) => top.note = Some(error_text(&e)),
                    (None, Ok(_)) => {}
                }
            }
            Done::Providers(r) => match r {
                Ok(v) => {
                    self.providers = v
                        .get("providers")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    self.agent.providers = self.providers.clone();
                    if let Some(f) = v.get("authFile").and_then(Value::as_str) {
                        self.auth_file = Some(f.to_string());
                    }
                    let rows = self.provider_rows();
                    for s in self
                        .picker
                        .iter_mut()
                        .filter(|s| s.kind == crate::picker::Kind::Providers)
                    {
                        if s.loading {
                            s.set_rows(rows.clone());
                        } else {
                            s.replace_rows(rows.clone());
                        }
                    }
                }
                Err(e) => {
                    if let Some(top) = self.picker.last_mut() {
                        top.loading = false;
                        top.note = Some(error_text(&e));
                    }
                }
            },
            Done::Added(r) => self.added(r),
            Done::LoggedIn(id, r) => {
                let at = self.picker.iter().rposition(|s| {
                    s.kind == crate::picker::Kind::Key && s.provider.as_deref() == Some(id.as_str())
                });
                let Some(at) = at else {
                    // The key field was closed while the key was checked: the answer still counts.
                    let name = self.provider_name(&id);
                    match r {
                        Ok(v) => {
                            let note = v
                                .get("warning")
                                .and_then(Value::as_str)
                                .unwrap_or("key checked and saved");
                            self.info(format!("{name}: {note}"));
                        }
                        Err(e) => self.error(format!(
                            "{name}: {}",
                            e.data
                                .as_ref()
                                .and_then(|d| d["details"].as_str())
                                .map_or_else(|| error_text(&e), str::to_string)
                        )),
                    }
                    self.list_providers();
                    return;
                };
                match r {
                    Err(e) => {
                        if let Some(s) = self.picker.get_mut(at) {
                            s.loading = false;
                            s.info = None;
                            // The agent's own words, without the protocol's name for the error.
                            s.note = Some(
                                e.data
                                    .as_ref()
                                    .and_then(|d| d["details"].as_str())
                                    .map_or_else(|| error_text(&e), str::to_string),
                            );
                        }
                    }
                    Ok(v) => {
                        // The key field goes, and the key with it; its provider's models take its place.
                        self.picker.truncate(at);
                        self.list_providers();
                        let mut screen = crate::picker::Screen::new(
                            crate::picker::Kind::Model,
                            format!("Models · {}", self.provider_name(&id)),
                        );
                        screen.provider = Some(id.clone());
                        let wrapped = json!({"providers": [{
                            "name": self.provider_name(&id),
                            "models": v.get("models").cloned().unwrap_or_default(),
                        }]});
                        screen.set_rows(self.model_rows(&wrapped).0);
                        screen.info = Some(match v.get("warning").and_then(Value::as_str) {
                            Some(w) => w.to_string(),
                            None => "key checked and saved · choose a model".to_string(),
                        });
                        self.picker.push(screen);
                    }
                }
            }
            Done::Removed(id, r) => {
                let name = self.provider_name(&id);
                if r.is_ok() {
                    self.models
                        .retain(|(v, _)| pickers::model_provider(v) != Some(id.as_str()));
                }
                if let Some(top) = self.picker.last_mut() {
                    match r {
                        Ok(_) => top.info = Some(format!("removed {name} and its key")),
                        Err(e) => top.note = Some(error_text(&e)),
                    }
                }
                self.list_providers();
            }
            Done::LoggedOut(id, r) => {
                match r {
                    Ok(_) => {
                        let name = self.provider_name(&id);
                        if let Some(top) = self.picker.last_mut() {
                            top.info = Some(format!("forgot the key saved for {name}"));
                        }
                    }
                    Err(e) => {
                        if let Some(top) = self.picker.last_mut() {
                            top.note = Some(error_text(&e));
                        }
                    }
                }
                self.list_providers();
            }
        }
    }
}
