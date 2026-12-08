//! Pickers: a window in the middle of the screen with a search line over a list, for choosing a model, a session
//! and the like. Pickers stack, so one can open another, and Esc goes back one step. Every picker takes the same
//! keys: letters search, Up and Down choose, Enter picks, Esc clears the search and then goes back. The screens
//! that are not a list are fields: the key field takes a secret instead of a search and never shows it, and the
//! steps of adding a provider take its address and name.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What a picker lists, which decides what picking a row does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Models of every connected provider, or of `Screen::provider` alone.
    Model,
    /// The agent's modes: whether tools ask before they run.
    Mode,
    /// How hard the model thinks.
    Thinking,
    /// The session's subagents, to open one's work.
    Agents,
    /// The commands the session runs in the background, to see one's output or stop it.
    Jobs,
    /// Stored sessions: of this folder, of every folder, or the archived ones.
    Sessions {
        list: Listing,
    },
    Providers,
    /// The API key of `Screen::provider`.
    Key,
    /// The kind of API of a provider to add (`/providers` › Other).
    Api,
    /// A step of adding a provider; `Screen::provider` holds the kind of API picked.
    Field(Step),
    /// The user's messages in the session, newest first, to go back to one.
    Rewind,
    /// Whether going back to the message at this place in the history puts the files back too.
    RewindHow {
        index: usize,
    },
    /// Whether to carry out the plan the model proposed in plan mode, and in which mode.
    Plan,
    /// The user's messages in the session, newest first, to branch the conversation at one.
    Branch,
    /// The sessions branched from the same conversation as this one, to switch to one.
    Branches,
}

/// Which sessions the session picker lists; Tab goes on to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Listing {
    /// Of this folder, unarchived.
    Folder,
    /// Of every folder, unarchived.
    All,
    /// The archived ones, of every folder.
    Archived,
}

impl Listing {
    pub fn next(self) -> Listing {
        match self {
            Listing::Folder => Listing::All,
            Listing::All => Listing::Archived,
            Listing::Archived => Listing::Folder,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Listing::Folder => "Sessions · this folder",
            Listing::All => "Sessions · all folders",
            Listing::Archived => "Sessions · archived",
        }
    }
}

/// A step of adding a provider at an address of the person's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Address,
    Name,
    /// Its key, which may be left empty: a local server often needs none.
    Key,
}

/// What a `/providers` row's id starts with when it is an agent to switch to rather than a provider.
pub const AGENT_ROW: &str = "agent:";

/// The id of the `/providers` row that adds a provider at an address of the person's.
pub const OTHER_ROW: &str = "other:";

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub title: String,
    /// Shown dimmed on the right: an age, a folder.
    pub detail: String,
    /// Rows with the same group follow each other under its name while nothing is typed; "" for none.
    pub group: String,
    /// The model or session in use, marked in the list and chosen when the picker opens.
    pub current: bool,
    /// Ctrl+D may remove it: a session not open, a key saved here.
    pub deletable: bool,
    /// Ctrl+D takes the whole of it away, not only its key: a provider added here.
    pub removes: bool,
}

pub struct Screen {
    pub kind: Kind,
    pub title: String,
    pub rows: Vec<Row>,
    pub query: String,
    /// Position in `shown()`.
    pub selected: usize,
    /// First line of `lines()` on screen, moved as the drawing keeps the selection in view.
    pub first: std::cell::Cell<usize>,
    pub loading: bool,
    /// An error to show under the list.
    pub note: Option<String>,
    /// News that is not an error, shown in its place.
    pub info: Option<String>,
    /// The row a first Ctrl+D marked; a second one deletes it.
    pub confirm: Option<String>,
    /// The provider a model list is limited to, or whose key is asked for.
    pub provider: Option<String>,
    /// The key typed so far. Drawn only as dots and never put in the search, the transcript or a log.
    pub secret: String,
    /// Lines shown above the key field.
    pub prompt: Vec<String>,
}

/// A line of the list: a group's name, or a row (its index in `rows`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    Group(usize),
    Row(usize),
}

/// What a key asks the app to do.
#[derive(Debug, PartialEq)]
pub enum Action {
    None,
    /// Go back one picker.
    Back,
    Pick(String),
    Delete(String),
    /// Ctrl+A on a session: into the archive, or back out of it in the archived list.
    Archive(String),
    /// Tab: switch what is listed (this folder, all of them, the archived sessions).
    Toggle,
    /// Tab in the model list: on to the providers.
    Providers,
    /// Enter on a search that matches no model: use what was typed as a model id.
    Typed(String),
    /// Ctrl+K on a provider: type a new key for it.
    NewKey(String),
    /// Enter in the key field.
    Submit(String),
}

impl Screen {
    pub fn new(kind: Kind, title: impl Into<String>) -> Self {
        Screen {
            kind,
            title: title.into(),
            rows: Vec::new(),
            query: String::new(),
            selected: 0,
            first: Default::default(),
            loading: true,
            note: None,
            info: None,
            confirm: None,
            provider: None,
            secret: String::new(),
            prompt: Vec::new(),
        }
    }

    /// The field for provider `id`'s key, under `prompt`.
    pub fn key_field(id: &str, name: &str, prompt: Vec<String>) -> Self {
        let mut s = Screen::new(Kind::Key, format!("{name} key"));
        s.provider = Some(id.to_string());
        s.prompt = prompt;
        s.loading = false;
        s
    }

    /// A step of adding a provider of API `api`, with `value` typed in already.
    pub fn field(step: Step, api: &str, value: &str, prompt: Vec<String>) -> Self {
        let title = match step {
            Step::Address => "Address",
            Step::Name => "Name",
            Step::Key => "Key",
        };
        let mut s = Screen::new(Kind::Field(step), title);
        s.provider = Some(api.to_string());
        s.secret = value.to_string();
        s.prompt = prompt;
        s.loading = false;
        s
    }

    /// Whether it takes a line typed in rather than a search over a list.
    pub fn is_field(&self) -> bool {
        matches!(self.kind, Kind::Key | Kind::Field(_))
    }

    /// Whether what is typed into it stays hidden: a key.
    pub fn hides(&self) -> bool {
        matches!(self.kind, Kind::Key | Kind::Field(Step::Key))
    }

    /// Fills the list again, keeping the selected row where it still is.
    pub fn replace_rows(&mut self, rows: Vec<Row>) {
        let was = self.selected_row().map(|r| r.id.clone());
        let first = self.first.get();
        self.set_rows(rows);
        if let Some(at) = was.and_then(|id| {
            let shown = self.shown();
            shown
                .iter()
                .position(|&i| self.rows.get(i).is_some_and(|r| r.id == id))
        }) {
            self.selected = at;
            self.first.set(first);
        }
    }

    /// Text pasted while this picker is open: into the key, or into the search.
    pub fn paste(&mut self, text: &str) {
        if self.is_field() {
            if !self.loading {
                // A key or an address has no spaces; a copied one often ends in a newline. A name may have some.
                let spaces = self.kind == Kind::Field(Step::Name);
                let text = text.lines().collect::<Vec<_>>().join(" ");
                self.secret
                    .extend(text.chars().filter(|c| spaces || !c.is_whitespace()));
                self.note = None;
            }
            return;
        }
        let text: String = text.lines().collect::<Vec<_>>().join(" ");
        let q = format!("{}{}", self.query, text.trim());
        self.set_query(q);
    }

    /// Fills the list and selects the row in use, if there is one.
    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.loading = false;
        self.first.set(0);
        let shown = self.shown();
        self.selected = shown
            .iter()
            .position(|&i| self.rows.get(i).is_some_and(|r| r.current))
            .unwrap_or(0);
    }

    /// Puts in `rows` as they stand now, keeping the selected one selected while it is still there.
    pub fn update_rows(&mut self, rows: Vec<Row>) {
        let at = self.selected_row().map(|r| r.id.clone());
        self.set_rows(rows);
        if let Some(i) = at.and_then(|id| {
            self.shown()
                .iter()
                .position(|&i| self.rows.get(i).is_some_and(|r| r.id == id))
        }) {
            self.selected = i;
        }
    }

    /// The rows that match the search, as indices into `rows`: in their own order while nothing is typed, best
    /// match first otherwise.
    pub fn shown(&self) -> Vec<usize> {
        if self.query.is_empty() {
            return (0..self.rows.len()).collect();
        }
        let query = self.query.to_lowercase();
        let mut scored: Vec<(u32, usize)> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let title = crate::slash::score(&query, &r.title.to_lowercase());
                // The detail counts for less, so a title match comes first.
                let detail =
                    crate::slash::score(&query, &r.detail.to_lowercase()).map(|s| s + 5000);
                Some((title.into_iter().chain(detail).min()?, i))
            })
            .collect();
        scored.sort_by_key(|(s, _)| *s);
        scored.into_iter().map(|(_, i)| i).collect()
    }

    /// The lines drawn for `shown`: group names between the rows while nothing is typed.
    pub fn lines(&self, shown: &[usize]) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut group: Option<&str> = None;
        for &i in shown {
            let Some(row) = self.rows.get(i) else {
                continue;
            };
            let g = row.group.as_str();
            if self.query.is_empty() && !g.is_empty() && group != Some(g) {
                lines.push(Line::Group(i));
            }
            group = Some(g);
            lines.push(Line::Row(i));
        }
        lines
    }

    pub fn selected_row(&self) -> Option<&Row> {
        self.shown()
            .get(self.selected)
            .and_then(|&i| self.rows.get(i))
    }

    /// Keeps the selected row inside a window of `rows` lines and returns the window's first line.
    pub fn scroll(&self, rows: usize) -> usize {
        let shown = self.shown();
        let lines = self.lines(&shown);
        let Some(at) = shown
            .get(self.selected)
            .and_then(|&i| lines.iter().position(|l| *l == Line::Row(i)))
        else {
            self.first.set(0);
            return 0;
        };
        // A group's name stays on screen with its first row.
        let group_above = at
            .checked_sub(1)
            .and_then(|above| lines.get(above))
            .is_some_and(|l| matches!(l, Line::Group(_)));
        let top = if group_above { at - 1 } else { at };
        let rows = rows.max(1);
        let mut first = self.first.get().min(lines.len().saturating_sub(rows));
        if top < first {
            first = top;
        } else if at >= first + rows {
            first = at + 1 - rows;
        }
        self.first.set(first);
        first
    }

    pub fn key(&mut self, key: KeyEvent, page: usize) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.is_field() {
            return self.key_field_key(key, ctrl);
        }
        let len = self.shown().len();
        if !matches!(key.code, KeyCode::Char('d') if ctrl) {
            self.confirm = None;
        }
        match key.code {
            KeyCode::Esc if !self.query.is_empty() => self.set_query(String::new()),
            KeyCode::Esc => return Action::Back,
            KeyCode::Enter => {
                if let Some(r) = self.selected_row() {
                    return Action::Pick(r.id.clone());
                }
                if self.kind == Kind::Model && !self.query.trim().is_empty() {
                    return Action::Typed(self.query.trim().to_string());
                }
            }
            KeyCode::Up if len > 0 => {
                self.selected = self.selected.checked_sub(1).unwrap_or(len - 1)
            }
            KeyCode::Down if len > 0 => self.selected = (self.selected + 1) % len,
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(page.max(1)),
            KeyCode::PageDown if len > 0 => {
                self.selected = (self.selected + page.max(1)).min(len - 1)
            }
            KeyCode::Tab if matches!(self.kind, Kind::Sessions { .. }) => return Action::Toggle,
            KeyCode::Tab if self.kind == Kind::Model => return Action::Providers,
            KeyCode::Char('a') if ctrl && matches!(self.kind, Kind::Sessions { .. }) => {
                if let Some(r) = self.selected_row() {
                    return Action::Archive(r.id.clone());
                }
            }
            KeyCode::Char('k') if ctrl && self.kind == Kind::Providers => match self.selected_row()
            {
                Some(r) if r.id.starts_with(AGENT_ROW) => {
                    self.note = Some("it signs in with its own program, not with a key".into());
                }
                Some(r) => return Action::NewKey(r.id.clone()),
                None => {}
            },
            KeyCode::Char('d')
                if ctrl
                    && matches!(
                        self.kind,
                        Kind::Sessions { .. } | Kind::Providers | Kind::Jobs
                    ) =>
            {
                let Some(r) = self.selected_row() else {
                    return Action::None;
                };
                if !r.deletable {
                    self.note = Some(match self.kind {
                        Kind::Providers if r.id.starts_with(AGENT_ROW) => {
                            "it signs in with its own program; sign out there".into()
                        }
                        Kind::Providers => {
                            "only a key saved in codezal can be forgotten here".into()
                        }
                        Kind::Jobs => "it has ended already".into(),
                        _ => "the open session cannot be deleted".into(),
                    });
                } else if self.confirm.as_deref() == Some(r.id.as_str()) {
                    let id = r.id.clone();
                    self.confirm = None;
                    return Action::Delete(id);
                } else {
                    self.confirm = Some(r.id.clone());
                }
            }
            KeyCode::Backspace => {
                let mut q = self.query.clone();
                q.pop();
                self.set_query(q);
            }
            KeyCode::Char(c) if !ctrl => {
                let q = format!("{}{c}", self.query);
                self.set_query(q);
            }
            _ => {}
        }
        Action::None
    }

    fn set_query(&mut self, q: String) {
        self.query = q;
        self.selected = 0;
        self.first.set(0);
        self.note = None;
    }

    fn key_field_key(&mut self, key: KeyEvent, ctrl: bool) -> Action {
        if key.code == KeyCode::Esc {
            return Action::Back;
        }
        // While the key is being checked it stays as it was sent.
        if self.loading {
            return Action::None;
        }
        // Only a provider's key may be left empty.
        let may_be_empty = self.kind == Kind::Field(Step::Key);
        let spaces = self.kind == Kind::Field(Step::Name);
        match key.code {
            KeyCode::Enter if may_be_empty || !self.secret.trim().is_empty() => {
                return Action::Submit(self.secret.trim().to_string())
            }
            KeyCode::Backspace => {
                self.secret.pop();
            }
            KeyCode::Char('u') if ctrl => self.secret.clear(),
            KeyCode::Char(c) if !ctrl && (spaces || !c.is_whitespace()) => self.secret.push(c),
            _ => return Action::None,
        }
        self.note = None;
        Action::None
    }

    /// The keys this picker takes, for its last line.
    pub fn hints(&self) -> String {
        match self.kind {
            Kind::Model => "↑↓ choose · Enter use · Tab providers · Esc back".into(),
            Kind::Mode | Kind::Thinking => "↑↓ choose · Enter use · Esc back".into(),
            Kind::Agents => "↑↓ choose · Enter see its work · Esc back".into(),
            Kind::Jobs => "↑↓ choose · Enter see its output · Ctrl+D stop · Esc back".into(),
            // Agents sign in with their own programs: the keys are only for providers.
            Kind::Providers if self.rows.iter().all(|r| r.id.starts_with(AGENT_ROW)) => {
                "↑↓ choose · Enter switch · Esc back".into()
            }
            Kind::Providers => format!(
                "↑↓ choose · Enter connect · Ctrl+K new key · Ctrl+D {} · Esc back",
                match self.selected_row().is_some_and(|r| r.removes) {
                    true => "remove",
                    false => "forget key",
                }
            ),
            Kind::Key => "Enter check and save · Ctrl+U clear · Esc back".into(),
            Kind::Api => "↑↓ choose · Enter next · Esc back".into(),
            Kind::Field(Step::Key) => "Enter check and add · Ctrl+U clear · Esc back".into(),
            Kind::Field(_) => "Enter next · Ctrl+U clear · Esc back".into(),
            Kind::Sessions { list } => format!(
                "↑↓ choose · Enter open · Ctrl+A {} · Ctrl+D delete · Tab {} · Esc back",
                if list == Listing::Archived {
                    "take out"
                } else {
                    "archive"
                },
                match list.next() {
                    Listing::Folder => "this folder",
                    Listing::All => "all folders",
                    Listing::Archived => "archived",
                }
            ),
            Kind::Rewind => "↑↓ choose · Enter go back to it · Esc back".into(),
            Kind::RewindHow { .. } => "↑↓ choose · Enter go back · Esc back".into(),
            Kind::Plan => "↑↓ choose · Enter pick · Esc keep planning".into(),
            Kind::Branch => "↑↓ choose · Enter branch before it · Esc back".into(),
            Kind::Branches => "↑↓ choose · Enter open · Esc back".into(),
        }
    }
}

/// How long ago `then` was, in a few characters: now, 5m, 3h, 2d, 1w, 4mo, 1y.
pub fn age(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        s if s < 60 => "now".into(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s if s < 7 * 86_400 => format!("{}d", s / 86_400),
        s if s < 30 * 86_400 => format!("{}w", s / (7 * 86_400)),
        s if s < 365 * 86_400 => format!("{}mo", s / (30 * 86_400)),
        s => format!("{}y", s / (365 * 86_400)),
    }
}

/// The group a day falls in, counted back from today: Today, Yesterday, This week, Earlier.
pub fn day_group(days_ago: i64) -> &'static str {
    match days_ago {
        i64::MIN..=0 => "Today",
        1 => "Yesterday",
        2..=6 => "This week",
        _ => "Earlier",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, group: &str, current: bool) -> Row {
        Row {
            id: id.into(),
            title: id.into(),
            detail: String::new(),
            group: group.into(),
            current,
            deletable: !current,
            removes: false,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn sessions() -> Screen {
        let mut s = Screen::new(
            Kind::Sessions {
                list: Listing::Folder,
            },
            "Sessions",
        );
        s.set_rows(vec![
            row("alpha", "Today", false),
            row("beta", "Today", true),
            row("gamma", "Earlier", false),
        ]);
        s
    }

    #[test]
    fn opens_on_the_row_in_use_and_shows_groups_until_you_type() {
        let mut s = sessions();
        assert_eq!(s.selected_row().unwrap().id, "beta");
        let shown = s.shown();
        assert_eq!(
            s.lines(&shown),
            [
                Line::Group(0),
                Line::Row(0),
                Line::Row(1),
                Line::Group(2),
                Line::Row(2)
            ]
        );
        s.key(key(KeyCode::Char('g')), 5);
        assert_eq!(s.lines(&s.shown()), [Line::Row(2)]);
        assert_eq!(s.key(key(KeyCode::Enter), 5), Action::Pick("gamma".into()));
    }

    #[test]
    fn esc_clears_the_search_before_it_goes_back() {
        let mut s = sessions();
        s.key(key(KeyCode::Char('x')), 5);
        assert_eq!(s.key(key(KeyCode::Esc), 5), Action::None);
        assert!(s.query.is_empty());
        assert_eq!(s.key(key(KeyCode::Esc), 5), Action::Back);
    }

    #[test]
    fn deleting_takes_two_presses_and_never_the_open_session() {
        let mut s = sessions();
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        // The open session.
        assert_eq!(s.key(ctrl_d, 5), Action::None);
        assert!(s.note.is_some());
        s.key(key(KeyCode::Down), 5);
        assert_eq!(s.key(ctrl_d, 5), Action::None);
        assert_eq!(s.confirm.as_deref(), Some("gamma"));
        // Moving away cancels the first press.
        s.key(key(KeyCode::Up), 5);
        s.key(key(KeyCode::Down), 5);
        assert_eq!(s.key(ctrl_d, 5), Action::None);
        assert_eq!(s.key(ctrl_d, 5), Action::Delete("gamma".into()));
    }

    #[test]
    fn ctrl_a_archives_the_chosen_session_even_the_open_one_and_tab_goes_round_the_lists() {
        let mut s = sessions();
        let ctrl_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(s.key(ctrl_a, 5), Action::Archive("beta".into()));
        assert_eq!(s.key(key(KeyCode::Tab), 5), Action::Toggle);
        let order: Vec<Listing> = std::iter::successors(Some(Listing::Folder), |l| Some(l.next()))
            .take(4)
            .collect();
        assert_eq!(
            order,
            [
                Listing::Folder,
                Listing::All,
                Listing::Archived,
                Listing::Folder
            ]
        );
        assert!(s.hints().contains("Ctrl+A archive"));
        s.kind = Kind::Sessions {
            list: Listing::Archived,
        };
        assert!(s.hints().contains("Ctrl+A take out"));
    }

    #[test]
    fn the_window_keeps_the_selection_and_its_group_name_in_view() {
        let mut s = Screen::new(Kind::Model, "Models");
        s.set_rows((0..20).map(|i| row(&format!("m{i}"), "", false)).collect());
        s.selected = 15;
        assert_eq!(s.scroll(5), 11);
        s.selected = 0;
        assert_eq!(s.scroll(5), 0);
        let mut g = sessions();
        g.selected = 2;
        let g = g;
        // "Earlier" sits on line 3; with two lines it shows above gamma.
        assert_eq!(g.scroll(2), 3);
    }

    #[test]
    fn ages_and_day_groups() {
        assert_eq!(age(30), "now");
        assert_eq!(age(5 * 60), "5m");
        assert_eq!(age(3 * 3600), "3h");
        assert_eq!(age(2 * 86_400), "2d");
        assert_eq!(age(400 * 86_400), "1y");
        assert_eq!(day_group(0), "Today");
        assert_eq!(day_group(1), "Yesterday");
        assert_eq!(day_group(4), "This week");
        assert_eq!(day_group(30), "Earlier");
    }

    #[test]
    fn the_key_field_takes_typing_and_pastes_but_not_spaces_and_holds_still_while_checked() {
        let mut s = Screen::key_field("deepseek", "DeepSeek", vec![]);
        for c in "sk-1 2".chars() {
            s.key(key(KeyCode::Char(c)), 5);
        }
        s.paste("34\n");
        assert_eq!(s.secret, "sk-1234");
        assert!(s.query.is_empty());
        assert_eq!(
            s.key(key(KeyCode::Enter), 5),
            Action::Submit("sk-1234".into())
        );
        s.loading = true;
        s.key(key(KeyCode::Backspace), 5);
        s.paste("x");
        assert_eq!(s.secret, "sk-1234");
        assert_eq!(s.key(key(KeyCode::Esc), 5), Action::Back);
        let ctrl_u = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        s.loading = false;
        s.key(ctrl_u, 5);
        assert!(s.secret.is_empty());
        assert_eq!(s.key(key(KeyCode::Enter), 5), Action::None);
    }

    #[test]
    fn a_name_takes_spaces_and_a_provider_key_may_be_left_empty() {
        let mut name = Screen::field(Step::Name, "openai", "lab", vec![]);
        for c in " box".chars() {
            name.key(key(KeyCode::Char(c)), 5);
        }
        assert_eq!(
            name.key(key(KeyCode::Enter), 5),
            Action::Submit("lab box".into())
        );
        let mut address = Screen::field(Step::Address, "openai", "", vec![]);
        assert_eq!(address.key(key(KeyCode::Enter), 5), Action::None);
        address.paste("http://x/v1 \n");
        assert_eq!(address.secret, "http://x/v1");
        let mut k = Screen::field(Step::Key, "openai", "", vec![]);
        assert!(k.hides() && !address.hides());
        assert_eq!(k.key(key(KeyCode::Enter), 5), Action::Submit(String::new()));
    }

    #[test]
    fn a_model_search_that_matches_nothing_is_used_as_the_model_id() {
        let mut s = Screen::new(Kind::Model, "Models");
        s.set_rows(vec![row("p::alpha", "P", true)]);
        assert_eq!(s.key(key(KeyCode::Tab), 5), Action::Providers);
        for c in "zeta-1".chars() {
            s.key(key(KeyCode::Char(c)), 5);
        }
        assert_eq!(
            s.key(key(KeyCode::Enter), 5),
            Action::Typed("zeta-1".into())
        );
    }

    #[test]
    fn refilling_a_list_keeps_the_selected_row() {
        let mut s = sessions();
        s.key(key(KeyCode::Down), 5);
        assert_eq!(s.selected_row().unwrap().id, "gamma");
        s.replace_rows(vec![
            row("new", "Today", false),
            row("alpha", "Today", false),
            row("beta", "Today", true),
            row("gamma", "Earlier", false),
        ]);
        assert_eq!(s.selected_row().unwrap().id, "gamma");
    }
}
