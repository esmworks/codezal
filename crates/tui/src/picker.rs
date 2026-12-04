//! Pickers: a window in the middle of the screen with a search line over a list, for choosing a model, a session
//! and the like. Pickers stack, so one can open another, and Esc goes back one step. Every picker takes the same
//! keys: letters search, Up and Down choose, Enter picks, Esc clears the search and then goes back.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What a picker lists, which decides what picking a row does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Model,
    /// Sessions of this folder, or of every folder.
    Sessions {
        all: bool,
    },
}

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
    /// The row a first Ctrl+D marked; a second one deletes it.
    pub confirm: Option<String>,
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
    /// Tab: switch what is listed (this folder or all of them).
    Toggle,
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
            confirm: None,
        }
    }

    /// Fills the list and selects the row in use, if there is one.
    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.loading = false;
        self.first.set(0);
        let shown = self.shown();
        self.selected = shown
            .iter()
            .position(|&i| self.rows[i].current)
            .unwrap_or(0);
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
            let g = self.rows[i].group.as_str();
            if self.query.is_empty() && !g.is_empty() && group != Some(g) {
                lines.push(Line::Group(i));
            }
            group = Some(g);
            lines.push(Line::Row(i));
        }
        lines
    }

    pub fn selected_row(&self) -> Option<&Row> {
        self.shown().get(self.selected).map(|&i| &self.rows[i])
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
        let top = if at > 0 && matches!(lines[at - 1], Line::Group(_)) {
            at - 1
        } else {
            at
        };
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
            KeyCode::Char('d') if ctrl && matches!(self.kind, Kind::Sessions { .. }) => {
                let Some(r) = self.selected_row() else {
                    return Action::None;
                };
                if r.current {
                    self.note = Some("the open session cannot be deleted".into());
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

    /// The keys this picker takes, for its last line.
    pub fn hints(&self) -> String {
        match self.kind {
            Kind::Model => "↑↓ choose · Enter use · Esc back".into(),
            Kind::Sessions { all } => format!(
                "↑↓ choose · Enter open · Ctrl+D delete · Tab {} · Esc back",
                if all { "this folder" } else { "all folders" }
            ),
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
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn sessions() -> Screen {
        let mut s = Screen::new(Kind::Sessions { all: false }, "Sessions");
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
}
