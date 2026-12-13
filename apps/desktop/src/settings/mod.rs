//! The settings screen: it takes the whole window, with its pages listed on the left and searched by name. It has
//! only pages whose every row does something: the window's own preferences, what codezal lets a client read and
//! change over ACP, and files codezal reads, opened for editing rather than rewritten here.

mod add_provider;
mod archive;
pub mod calls;
mod catalog;
mod catalog_words;
mod connection;
mod diagnostics;
mod general;
mod logos;
mod memory;
pub mod model;
mod personal;
mod picked;
pub mod prefs;
mod services;
mod shortcuts;
mod skills;
mod subagents;
mod subscriptions;
pub mod usage;
pub mod view;
pub mod words;

use std::path::PathBuf;
use std::sync::mpsc;

use rune::{Icon, LoginItemStatus, TextEdit, Tx};

use crate::host::Host;
use crate::icons;
use calls::{Answer, Call};
use prefs::Prefs;

pub use view::view;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Shortcuts,
    Personal,
    Model,
    Connection,
    Services,
    Agents,
    Memory,
    Skills,
    Usage,
    Diagnostics,
    Archive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Prefs,
    Manage,
    Archive,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Prefs, Group::Manage, Group::Archive];

    pub fn title(self) -> &'static str {
        match self {
            Group::Prefs => words::group_prefs(),
            Group::Manage => words::group_manage(),
            Group::Archive => words::group_archive(),
        }
    }
}

impl Page {
    pub const ALL: [Page; 12] = [
        Page::General,
        Page::Shortcuts,
        Page::Personal,
        Page::Model,
        Page::Connection,
        Page::Services,
        Page::Agents,
        Page::Memory,
        Page::Skills,
        Page::Usage,
        Page::Diagnostics,
        Page::Archive,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Page::General => "general",
            Page::Shortcuts => "shortcuts",
            Page::Personal => "personal",
            Page::Model => "model",
            Page::Connection => "connection",
            Page::Services => "services",
            Page::Agents => "agents",
            Page::Memory => "memory",
            Page::Skills => "skills",
            Page::Usage => "usage",
            Page::Diagnostics => "diagnostics",
            Page::Archive => "archive",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::General => words::page_general(),
            Page::Shortcuts => words::page_shortcuts(),
            Page::Personal => words::page_personal(),
            Page::Model => words::page_model(),
            Page::Connection => words::page_connection(),
            Page::Services => words::page_services(),
            Page::Agents => words::page_agents(),
            Page::Memory => memory::words::title(),
            Page::Skills => skills::words::title(),
            Page::Usage => usage::words::title(),
            Page::Diagnostics => words::page_diagnostics(),
            Page::Archive => words::page_archive(),
        }
    }

    pub fn group(self) -> Group {
        match self {
            Page::General | Page::Shortcuts | Page::Personal => Group::Prefs,
            Page::Model
            | Page::Connection
            | Page::Services
            | Page::Agents
            | Page::Memory
            | Page::Skills
            | Page::Usage
            | Page::Diagnostics => Group::Manage,
            Page::Archive => Group::Archive,
        }
    }

    pub fn icon(self) -> &'static Icon {
        match self {
            Page::General => &icons::SETTINGS,
            Page::Shortcuts => &icons::KEYBOARD,
            Page::Personal => &icons::PENCIL,
            Page::Model => &icons::BOX,
            Page::Connection => &icons::GLOBE,
            Page::Services => &icons::PLUG,
            Page::Agents => &icons::BOT,
            Page::Memory => &icons::BRAIN,
            Page::Skills => &icons::LIST,
            Page::Usage => &icons::CHANGES,
            Page::Diagnostics => &icons::BUG,
            Page::Archive => &icons::ARCHIVE,
        }
    }

    /// Whether a search finds this page, by its name or the words it is also known by.
    pub fn matches(self, query: &str) -> bool {
        let query = fold(query);
        let query = query.trim();
        query.is_empty()
            || fold(&format!("{} {}", self.title(), words::keywords(self))).contains(query)
    }
}

/// Text as a search compares it: lower case, with Turkish and other marked letters read as their plain ones, so
/// "gorunum" finds "Görünüm" and "İ" finds "i".
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(|c| match c {
            'ı' | 'İ' | 'I' | 'î' | 'Î' => vec!['i'],
            'ş' | 'Ş' => vec!['s'],
            'ğ' | 'Ğ' => vec!['g'],
            'ü' | 'Ü' | 'û' | 'Û' => vec!['u'],
            'ö' | 'Ö' => vec!['o'],
            'ç' | 'Ç' => vec!['c'],
            'â' | 'Â' => vec!['a'],
            c => c.to_lowercase().collect(),
        })
        .collect()
}

pub struct Settings {
    pub open: bool,
    pub page: Page,
    pub search: TextEdit,
    pub prefs: Prefs,
    path: Option<PathBuf>,
    /// Whether the window last asked the system to stay awake.
    awake: bool,
    /// Whether the app opens at login, read when the screen opens; none until the system answers.
    pub login: Option<LoginItemStatus>,
    login_rx: Option<mpsc::Receiver<LoginItemStatus>>,
    pub personal: personal::State,
    pub connection: connection::State,
    pub model: model::State,
    pub diagnostics: diagnostics::State,
    pub services: services::State,
    pub subagents: subagents::State,
    pub memory: memory::State,
    pub skills: skills::State,
    pub usage: usage::State,
    pub picked: picked::State,
}

impl Settings {
    pub fn load() -> Settings {
        let path = prefs::path();
        Settings {
            open: false,
            page: Page::General,
            search: TextEdit::new(""),
            prefs: Prefs::load(path.as_deref()),
            path,
            awake: false,
            login: None,
            login_rx: None,
            personal: personal::State::default(),
            connection: connection::State::default(),
            model: model::State::default(),
            diagnostics: diagnostics::State::default(),
            services: services::State::default(),
            subagents: subagents::State::default(),
            memory: memory::State::default(),
            skills: skills::State::default(),
            usage: usage::State::default(),
            picked: picked::State::default(),
        }
    }

    pub fn save(&self) {
        if let Err(e) = self.prefs.store(self.path.as_deref()) {
            eprintln!("codezal-desktop: could not keep the settings: {e}");
        }
    }

    /// Whether the window draws dark: the theme picked, or the system's when it follows the system.
    pub fn dark(&self, system_dark: bool) -> bool {
        self.prefs.theme.dark(system_dark)
    }
}

/// The language the window speaks: the one named at start, else the one picked here, else the system's.
pub fn language(asked: Option<String>, prefs: &Prefs) -> String {
    asked
        .or_else(|| prefs.language.clone())
        .unwrap_or_else(|| opencode_i18n::detect().to_owned())
}

/// Opens the screen on the page it was last on, or closes it; the menu's item and ⌘, come here.
pub fn toggle(s: &mut Host, tx: &mut Tx) {
    if s.settings.open {
        close(s, tx);
    } else {
        open(s, tx);
    }
}

/// Opens the settings on `page`.
pub fn open_at(s: &mut Host, page: Page, tx: &mut Tx) {
    s.settings.page = page;
    open(s, tx);
}

pub fn open(s: &mut Host, tx: &mut Tx) {
    s.settings.open = true;
    s.settings.search = TextEdit::new("");
    read_login(s);
    let page = s.settings.page;
    show(s, page, tx);
    tx.instant();
}

pub fn close(s: &mut Host, tx: &mut Tx) {
    s.settings.open = false;
    personal::leave(s);
    tx.instant();
}

/// Turns to a page and asks for what it shows.
pub fn show(s: &mut Host, page: Page, tx: &mut Tx) {
    if s.settings.page != page {
        personal::leave(s);
    }
    s.settings.page = page;
    // The settings picked for codezal have rows on these pages.
    if matches!(page, Page::General | Page::Model | Page::Connection) {
        picked::enter(s);
    }
    match page {
        Page::Personal => personal::enter(s),
        Page::Model => model::enter(s),
        Page::Connection => connection::enter(s),
        Page::Diagnostics => diagnostics::enter(s),
        Page::Services => services::enter(s),
        Page::Agents => subagents::enter(s),
        Page::Memory => memory::enter(s),
        Page::Skills => skills::enter(s),
        Page::Usage => usage::enter(s),
        _ => {}
    }
    tx.instant();
}

/// Reads whether the app opens at login off the window's thread, as the system may take a moment to say.
fn read_login(s: &mut Host) {
    let (send, rx) = mpsc::channel();
    let wake = s.waker.clone();
    std::thread::spawn(move || {
        let _ = send.send(rune::login_item_status());
        if let Some(w) = wake {
            w();
        }
    });
    s.settings.login_rx = Some(rx);
}

/// Turns opening at login on or off, then reads back what the system made of it.
pub fn set_login(s: &mut Host, on: bool) {
    let (send, rx) = mpsc::channel();
    let wake = s.waker.clone();
    std::thread::spawn(move || {
        let status = match rune::set_login_item(on) {
            Ok(status) => status,
            Err(_) => rune::login_item_status(),
        };
        let _ = send.send(status);
        if let Some(w) = wake {
            w();
        }
    });
    s.settings.login_rx = Some(rx);
}

/// What came in since the last frame; true when the screen has something new to show.
pub fn poll(s: &mut Host, tx: &mut Tx) -> bool {
    let mut changed = false;
    // The computer stays awake only while a turn runs, and only when asked to.
    let awake = s.settings.prefs.keep_awake && s.live;
    if awake != s.settings.awake {
        s.settings.awake = awake;
        tx.set_keep_awake(awake);
    }
    if let Some(rx) = &s.settings.login_rx
        && let Ok(status) = rx.try_recv()
    {
        s.settings.login = Some(status);
        s.settings.login_rx = None;
        changed = true;
    }
    changed |= diagnostics::poll(s);
    changed
}

/// Sends a call to the agent; nothing happens without one, as when it failed to start.
pub fn call(s: &mut Host, call: Call) {
    s.ask(crate::agent::Ask::Settings(call));
}

/// An answer from the agent to one of this screen's calls.
pub fn take(s: &mut Host, answer: Answer) {
    match answer {
        Answer::Providers(r) => connection::listed(s, r),
        Answer::LoggedIn { provider, result } => connection::logged_in(s, provider, result),
        Answer::LoggedOut(r) => connection::logged_out(s, r),
        Answer::Added(r) => add_provider::added(s, r),
        Answer::Removed { name, result } => add_provider::removed(s, name, result),
        Answer::Defaults(r) => model::read(s, r),
        Answer::McpListed(r) => services::listed(s, r),
        Answer::McpChanged { added, result } => services::changed(s, added, result),
        Answer::AgentsListed(r) => subagents::listed(s, r),
        Answer::MemoryListed(r) => memory::listed(s, r),
        Answer::MemoryChanged(r) => memory::changed(s, r),
        Answer::SkillsListed(r) => skills::listed(s, r),
        Answer::SkillsChanged(r) => skills::changed(s, r),
        Answer::Usage(r) => usage::taken(s, r),
        Answer::Settings(r) => picked::taken(s, r),
    }
}

/// Changes a preference, keeps it, and does what it needs done at once.
pub fn set_prefs(s: &mut Host, tx: &mut Tx, change: impl FnOnce(&mut Prefs)) {
    let before = s.settings.prefs.clone();
    change(&mut s.settings.prefs);
    let after = s.settings.prefs.clone();
    s.settings.save();
    if before.theme != after.theme {
        tx.set_color_scheme(after.theme.scheme());
    }
    if before.language != after.language {
        opencode_i18n::set_locale(&language(None, &after));
    }
    tx.instant();
}

#[cfg(test)]
mod tests {
    use super::{Page, fold};

    #[test]
    fn a_search_finds_pages_by_name_and_by_their_words_without_marks() {
        assert_eq!(fold("Görünüm İŞÇİ"), "gorunum isci");
        opencode_i18n::set_locale("tr");
        assert!(Page::General.matches("gorunum"));
        assert!(Page::General.matches("  "));
        assert!(Page::Connection.matches("ANAHTAR"));
        assert!(!Page::Archive.matches("tema"));
        let found: Vec<Page> = Page::ALL
            .into_iter()
            .filter(|p| p.matches("model"))
            .collect();
        assert_eq!(found, [Page::Model]);
    }
}
