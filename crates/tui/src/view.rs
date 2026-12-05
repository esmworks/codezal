//! Drawing.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use codezal_protocol::{ToolCallStatus, ToolKind};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap};
use ratatui::Frame;

use crate::app::{App, Entry, Page, Top};
use crate::groups::{self, Item};
use crate::keys::Action;
use crate::markdown::{clean, plain, render_cached, Blocks};
use crate::theme::{current as theme, fg};

/// Output lines shown under a tool call until the output is expanded.
const TOOL_PREVIEW_LINES: usize = 3;

/// The shortest time between two headings of a thought being written.
const HEAD_EVERY: Duration = Duration::from_secs(1);

/// Columns kept clear on each side of every entry's text, so the answers line up with the text of your messages
/// inside their panel instead of starting at the terminal's edge.
const INSET: u16 = 1;

/// An item of the transcript as last drawn: its lines, the panel behind them if any, and its height at `width`.
struct Drawn {
    item: Item,
    /// The entries it draws, as they were.
    entries: Vec<Entry>,
    width: u16,
    expanded: bool,
    lines: Vec<Line<'static>>,
    panel: Option<Color>,
    /// Rows of text, wrapped inside the inset at both sides.
    content: usize,
    /// Rows in all: the text, the panel's padding above and below, and the gap after the entry.
    rows: usize,
    /// The answer's Markdown blocks, so a growing answer redraws only its last block.
    blocks: Blocks,
    /// Where a subagent's row sits among the subagents called together.
    place: Option<Place>,
    /// The key of the group a click on it opens or closes.
    toggle: Option<String>,
    /// How long the turn ran, on a turn's folded work.
    took: Option<Duration>,
    /// On a thought: whether it was drawn whole, whether it was still being written, and the heading it showed
    /// then. A thought that ends before it finishes a sentence changes neither its text nor its heading.
    whole: bool,
    live: bool,
    head: Option<String>,
    /// Whether thoughts were drawn whole everywhere, as Ctrl+T sets: an opened "Explored" group draws them too.
    thoughts: bool,
}

/// What a click on a row of the transcript does.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// Opens the work of the subagent this call started.
    Subagent(String),
    /// Opens or closes the group of this key.
    Toggle(String),
}

/// A subagent's row among the subagents called one after another, drawn as one list: the first row carries the
/// list's heading, the others sit right under it, and only the last leaves a gap.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    /// On the first row: how many subagents the list holds, how many of them work and how many wait for a free
    /// place, as only a few run at once.
    head: Option<(usize, usize, usize)>,
    last: bool,
    /// Whole seconds a working subagent has worked, so its row is drawn again as they pass.
    secs: Option<u64>,
}

/// The place of each subagent's row, `None` for every other entry.
fn places(entries: &[Entry]) -> Vec<Option<Place>> {
    let mut out = vec![None; entries.len()];
    let mut i = 0;
    while i < entries.len() {
        if !entries[i].is_subagent() {
            i += 1;
            continue;
        }
        let end = (i..entries.len())
            .find(|&j| !entries[j].is_subagent())
            .unwrap_or(entries.len());
        let count = |want: ToolCallStatus| {
            entries[i..end]
                .iter()
                .filter(|e| matches!(e, Entry::Tool { status, .. } if *status == want))
                .count()
        };
        let (working, waiting) = (
            count(ToolCallStatus::InProgress),
            count(ToolCallStatus::Pending),
        );
        for (j, slot) in out.iter_mut().enumerate().take(end).skip(i) {
            let secs = match &entries[j] {
                Entry::Tool {
                    status: ToolCallStatus::InProgress,
                    started: Some(t),
                    ..
                } => Some(t.elapsed().as_secs()),
                _ => None,
            };
            *slot = Some(Place {
                head: (j == i).then_some((end - i, working, waiting)),
                last: j + 1 == end,
                secs,
            });
        }
        i = end;
    }
    out
}

impl Drawn {
    /// Rows of padding above and below the text: one inside a panel, none without.
    fn pad(&self) -> usize {
        usize::from(self.panel.is_some())
    }
}

/// Lines of the transcript, kept per entry. Drawing Markdown and wrapping lines costs time in proportion to the
/// whole conversation, while a frame changes at most the last few entries: an entry is drawn again only when it,
/// the width or the expanded state differs from the last time.
#[derive(Default)]
pub struct DrawCache {
    drawn: Vec<Drawn>,
    /// Thoughts drawn whole rather than on one line each (Ctrl+T); a click turns one the other way.
    pub thoughts: bool,
    /// Whether whoever writes these entries still works, so a thought at their end is still being written.
    pub live: bool,
    /// The heading the thought being written shows: its place in the entries, the heading, and when it last
    /// changed.
    head: Option<(usize, String, Instant)>,
}

impl DrawCache {
    /// Brings the cache up to date with `entries` and returns each item's height in rows. Groups whose key is in
    /// `open` show what they hold; `expanded` shows every entry on its own, with all of its output. `fold`, when
    /// set, says whether the last turn still runs, and the work of the finished ones is folded, with how long the
    /// turn ran from `took`, by its message's place in `entries`.
    fn update(
        &mut self,
        entries: &[Entry],
        width: u16,
        expanded: bool,
        open: &HashSet<String>,
        fold: Option<bool>,
        took: &HashMap<usize, Duration>,
    ) -> Vec<usize> {
        let items = groups::items(entries, open, expanded, fold);
        self.drawn.truncate(items.len());
        let places = places(entries);
        for (i, item) in items.into_iter().enumerate() {
            let range = item.range();
            let place = match item {
                Item::One(j) => places[j].clone(),
                _ => None,
            };
            // Work starts right after the message of its turn.
            let turn_took = match item {
                Item::Steps { .. } => range
                    .start
                    .checked_sub(1)
                    .and_then(|u| took.get(&u))
                    .copied(),
                _ => None,
            };
            let toggle = groups::key(entries, &item);
            let thought = match (&item, &place) {
                (Item::One(j), None) => match &entries[*j] {
                    Entry::Thought(t) => Some((*j, t)),
                    _ => None,
                },
                _ => None,
            };
            // A thought turned by a click shows the other way from the rest.
            let clicked = toggle.as_ref().is_some_and(|k| open.contains(k));
            let whole = thought.is_some() && (expanded || self.thoughts != clicked);
            // A thought at the end of the entries of someone still working is still being written.
            let live = self.live && thought.is_some_and(|(j, _)| j + 1 == entries.len());
            let head = match thought {
                Some((j, t)) if live => self.live_head(j, t),
                _ => None,
            };
            if let Some(d) = self.drawn.get(i) {
                if d.width == width
                    && d.expanded == expanded
                    && same_shape(&d.item, &item)
                    && d.entries[..] == entries[range.clone()]
                    && d.place == place
                    && d.took == turn_took
                    && d.whole == whole
                    && d.live == live
                    && d.head == head
                    && d.thoughts == self.thoughts
                {
                    continue;
                }
            }
            let mut blocks = self
                .drawn
                .get_mut(i)
                .map(|d| std::mem::take(&mut d.blocks))
                .unwrap_or_default();
            // Lines that fit or centre themselves are laid out in the room left inside the inset.
            let inner = width.saturating_sub(2 * INSET).max(1);
            let (lines, panel) = match (&item, &place, thought) {
                (_, _, Some((_, t))) => {
                    (thought_lines(t, whole, live, head.as_deref(), inner), None)
                }
                (Item::One(j), Some(p), _) => {
                    (subagent_row(&entries[*j], p, expanded, inner), None)
                }
                (Item::One(j), None, _) => entry_lines(&entries[*j], &mut blocks, expanded, inner),
                (Item::Explored { open, .. }, _, _) => (
                    explored_lines(&entries[range.clone()], *open, self.thoughts),
                    None,
                ),
                (Item::Steps { open, .. }, _, _) => {
                    (steps_lines(&entries[range.clone()], *open, turn_took), None)
                }
            };
            let pad = usize::from(panel.is_some());
            let gap = place.as_ref().map_or(1, |p| usize::from(p.last));
            let content = Paragraph::new(lines.clone())
                .wrap(Wrap { trim: false })
                .line_count(inner);
            let d = Drawn {
                item,
                entries: entries[range].to_vec(),
                width,
                expanded,
                lines,
                panel,
                content,
                rows: content + 2 * pad + gap,
                blocks,
                place,
                toggle,
                took: turn_took,
                whole,
                live,
                head,
                thoughts: self.thoughts,
            };
            match self.drawn.get_mut(i) {
                Some(slot) => *slot = d,
                None => self.drawn.push(d),
            }
        }
        self.drawn.iter().map(|d| d.rows).collect()
    }

    /// The heading a thought being written shows: its latest finished sentence, changed at most once a
    /// `HEAD_EVERY`, so a fast stream does not make the line flicker. `None` until a sentence is finished.
    fn live_head(&mut self, at: usize, text: &str) -> Option<String> {
        let want = headline(text, false);
        let now = Instant::now();
        match (&mut self.head, want) {
            (Some((i, shown, since)), Some(w)) if *i == at => {
                if *shown != w && now.duration_since(*since) >= HEAD_EVERY {
                    *shown = w;
                    *since = now;
                }
            }
            (Some((i, ..)), None) if *i == at => {}
            (_, want) => self.head = want.map(|w| (at, w, now)),
        }
        self.head
            .as_ref()
            .filter(|(i, ..)| *i == at)
            .map(|(_, w, _)| w.clone())
    }

    /// For each of `height` screen rows drawn from item `first` on, skipping `skip` rows of it: what a click there
    /// does. A subagent's row opens its work and a group's rows open or close it; a list's heading and the gaps do
    /// nothing.
    fn targets(&self, first: usize, skip: usize, height: usize) -> Vec<Option<Target>> {
        let mut out = Vec::with_capacity(height);
        for (i, d) in self.drawn.iter().enumerate().skip(first) {
            let from = if i == first { skip } else { 0 };
            for r in from..d.rows {
                if out.len() == height {
                    return out;
                }
                let heading = d.place.as_ref().is_some_and(|p| p.head.is_some()) && r == 0;
                out.push(match (&d.entries[0], &d.place, &d.toggle) {
                    (_, _, Some(key)) if r < d.content => Some(Target::Toggle(key.clone())),
                    (Entry::Tool { id, .. }, Some(_), _) if !heading && r < d.content => {
                        Some(Target::Subagent(id.clone()))
                    }
                    _ => None,
                });
            }
        }
        out.resize(height, None);
        out
    }

    /// The first row of the group of `key`, counted from the top of the transcript.
    fn row_of(&self, key: &str) -> Option<usize> {
        let i = self
            .drawn
            .iter()
            .position(|d| d.toggle.as_deref() == Some(key))?;
        Some(self.drawn[..i].iter().map(|d| d.rows).sum())
    }
}

/// Whether two items draw the same way given the same entries: where they start does not matter.
fn same_shape(a: &Item, b: &Item) -> bool {
    match (a, b) {
        (Item::One(_), Item::One(_)) => true,
        (
            Item::Explored {
                range: r1,
                open: o1,
            },
            Item::Explored {
                range: r2,
                open: o2,
            },
        ) => r1.len() == r2.len() && o1 == o2,
        (
            Item::Steps {
                range: r1,
                open: o1,
            },
            Item::Steps {
                range: r2,
                open: o2,
            },
        ) => r1.len() == r2.len() && o1 == o2,
        _ => false,
    }
}

/// The group a click just opened or closed, taken once: its first row in the transcript and the screen row the
/// click was on.
fn held(app: &App, cache: &DrawCache) -> Option<(usize, usize)> {
    let (key, row) = app.hold.borrow_mut().take()?;
    Some((cache.row_of(&key)?, row))
}

/// The scroll offset that keeps a group's first row where it was clicked, `row` rows below the screen's top, now
/// that it opened or closed: opening it would otherwise push it up as the rows under it grow from the bottom.
fn hold(total: usize, at: usize, row: usize, height: usize) -> usize {
    (total + row)
        .saturating_sub(height + at)
        .min(total.saturating_sub(height))
}

/// The scroll offset from the bottom to draw with, and keep. While you read further up, text added below would
/// push what you read up the screen, so the offset grows by the rows added and the screen stays put; rows taken
/// away below, as a finished turn's work folds, shrink it the same way. It is then
/// capped at the top and kept capped, so a wheel spun past the top owes nothing when it turns back.
fn settle_scroll(up: usize, rows_before: usize, rows: usize, height: usize) -> usize {
    let mut up = up;
    if up > 0 && rows_before > 0 {
        // Rows taken away, as a turn's work folds once it ends, are taken from the offset the same way.
        up = up.saturating_add(rows).saturating_sub(rows_before);
    }
    up.min(rows.saturating_sub(height))
}

/// Which rows to draw: the entries from `first` on, skipping `skip` rows of the first.
fn window(rows: &[usize], height: usize, up: usize) -> (usize, usize) {
    let total: usize = rows.iter().sum();
    let top = total.saturating_sub(height).saturating_sub(up);
    let mut first = 0;
    let mut above = 0;
    while first < rows.len() && above + rows[first] <= top {
        above += rows[first];
        first += 1;
    }
    (first, top - above)
}

/// Draws the entries that reach `area`, each in its own rows: the panel's background first, then its text, which
/// is scrolled when the entry starts above the screen.
fn draw_transcript(buf: &mut Buffer, area: Rect, drawn: &[Drawn], first: usize, skip: usize) {
    let height = area.height as usize;
    let mut y = 0usize;
    for (i, d) in drawn[first..].iter().enumerate() {
        if y >= height {
            break;
        }
        let from = if i == 0 { skip } else { 0 };
        let shown = (d.rows - from).min(height - y);
        let to = from + shown;
        let row = |local: usize| area.y + (y + local - from) as u16;
        if let Some(bg) = d.panel {
            let end = to.min(d.rows - 1);
            if end > from {
                let r = Rect::new(area.x, row(from), area.width, (end - from) as u16);
                buf.set_style(r, Style::default().bg(bg));
            }
        }
        let pad = d.pad();
        let (a, b) = (from.max(pad), to.min(pad + d.content));
        if b > a {
            let r = Rect::new(
                area.x + INSET,
                row(a),
                area.width.saturating_sub(2 * INSET),
                (b - a) as u16,
            );
            Paragraph::new(d.lines.clone())
                .wrap(Wrap { trim: false })
                .scroll(((a - pad) as u16, 0))
                .render(r, buf);
        }
        y += shown;
    }
}

fn entry_lines(
    e: &Entry,
    blocks: &mut Blocks,
    expanded: bool,
    width: u16,
) -> (Vec<Line<'static>>, Option<Color>) {
    let dim = fg(theme().dim);
    match e {
        Entry::User(t) => (plain(t, Style::default()), Some(theme().user)),
        Entry::Agent(t) => (render_cached(t, blocks), None),
        Entry::Thought(t) => (plain(t, dim.add_modifier(Modifier::ITALIC)), None),
        Entry::Tool { .. } => (tool_lines(e, expanded), None),
        Entry::Plan(entries) => {
            let lines = entries
                .iter()
                .map(|p| {
                    let (mark, style) = match p.status.as_str() {
                        "completed" => ("[x]", dim),
                        "in_progress" => ("[>]", Style::default().add_modifier(Modifier::BOLD)),
                        _ => ("[ ]", Style::default()),
                    };
                    Line::styled(format!("{mark} {}", clean(&p.content)), style)
                })
                .collect();
            (lines, None)
        }
        Entry::Banner(newer) => (banner_lines(width, newer.as_deref()), None),
        Entry::Help(t) => (help_lines(t, width), None),
        Entry::Diff(shown) => (git_diff_lines(shown), None),
        Entry::Info(t) => (plain(t, dim), None),
        Entry::Error(t) => (plain(t, fg(theme().error)), None),
    }
}

/// "codezal" in block letters, two pixels to a cell. A word in one colour stays clear at four rows, where the
/// icon's thin curves broke into scattered pixels.
const WORDMARK: [&str; 4] = [
    "             ▄                ▄",
    "█▀▀▀ █▀▀█ █▀▀█ █▀▀█ ▀▀█▀ ▀▀▀█ █",
    "█    █  █ █  █ █▀▀▀ ▄▀   █▀▀█ █",
    "▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀",
];

/// The word, the version at its foot and the help below, each in the middle of the screen. A screen too narrow
/// for the word gets it as plain text; a help line too long for `width` is cut short rather than wrapped.
fn banner_lines(width: u16, newer: Option<&str>) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let version = env!("CARGO_PKG_VERSION");
    let width = width as usize;
    let mut lines: Vec<Line<'static>> = if width >= WORDMARK[0].chars().count() + 2 + version.len()
    {
        let last = WORDMARK.len() - 1;
        WORDMARK
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let mut spans = vec![Span::styled(*row, bold)];
                if i == last {
                    spans.push(Span::styled(format!("  {version}"), dim));
                }
                Line::from(spans)
            })
            .collect()
    } else {
        vec![Line::styled(
            cut(&format!("codezal {version}"), width),
            bold,
        )]
    };
    // The word's rows are as wide as the widest, with the version, so they move as one and the word stays whole.
    let word_width = lines.iter().map(Line::width).max().unwrap_or(0);
    let word_pad = width.saturating_sub(word_width) / 2;
    for line in &mut lines {
        line.spans.insert(0, Span::raw(" ".repeat(word_pad)));
    }
    // A blank row keeps the help from reading as part of the word.
    lines.push(Line::default());
    let help = cut(&crate::app::start_line(crate::keys::current()), width);
    let help_pad = width.saturating_sub(help.chars().count()) / 2;
    lines.push(Line::from(vec![
        Span::raw(" ".repeat(help_pad)),
        Span::styled(help, dim),
    ]));
    if let Some(v) = newer {
        let note = cut(
            &format!("codezal {v} is out: quit and run `codezal update`"),
            width,
        );
        let pad = width.saturating_sub(note.chars().count()) / 2;
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(pad)),
            Span::styled(note, fg(theme().accent)),
        ]));
    }
    lines
}

/// The `/help` list with each row cut to `width`: a wrapped row would start its second line under the names.
fn help_lines(text: &str, width: u16) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    clean(text)
        .lines()
        .map(|l| Line::styled(cut(l, width as usize), dim))
        .collect()
}

/// `/diff`'s changes: a file's first line in the accent colour, its other header lines and hunk lines dim, added
/// lines green and removed ones red, then the untracked files.
fn git_diff_lines(shown: &crate::gitdiff::Shown) -> Vec<Line<'static>> {
    use crate::gitdiff::Kind;
    let p = theme();
    let dim = fg(p.dim);
    let mut lines: Vec<Line<'static>> = shown
        .lines
        .iter()
        .map(|(kind, text)| {
            let style = match kind {
                Kind::File | Kind::UntrackedHead => fg(p.accent).add_modifier(Modifier::BOLD),
                Kind::Meta | Kind::Hunk => dim,
                Kind::Added | Kind::Untracked => fg(p.added),
                Kind::Removed => fg(p.removed),
                Kind::Context => Style::default(),
            };
            // A line is one row of the diff however it is cleaned; `clean` turns tabs into spaces.
            Line::styled(clean(text).replace('\n', " "), style)
        })
        .collect();
    if let Some(footer) = shown.footer() {
        lines.push(Line::styled(footer, dim));
    }
    lines
}

/// A tool call on one line, its mark, title and how long it took, with a few lines of its output under it. A
/// command shows the end of its output, where results and errors are, and so does a call that failed; reading,
/// searching and fetching show only how much they got, since the model read it, not you; other output shows its
/// start. Ctrl+O shows all of it.
fn tool_lines(e: &Entry, expanded: bool) -> Vec<Line<'static>> {
    let Entry::Tool {
        title,
        kind,
        detail,
        status,
        output,
        took,
        children,
        diff,
        looks,
        ..
    } = e
    else {
        return Vec::new();
    };
    let dim = fg(theme().dim);
    if let Some(change) = diff.as_ref().filter(|_| *status != ToolCallStatus::Failed) {
        let mut head = tool_head(title, *kind, *status);
        let mut note = vec![change.counts()];
        if let Some(t) = took {
            note.push(took_label(*t));
        }
        note.retain(|n| !n.is_empty());
        if !note.is_empty() {
            head.push(Span::styled(format!(" · {}", note.join(" · ")), dim));
        }
        let mut lines = vec![Line::from(head)];
        lines.extend(diff_lines(change, expanded));
        return lines;
    }
    let output = clean(output);
    let out: Vec<&str> = output.lines().collect();
    let failed = *status == ToolCallStatus::Failed;
    // A command that only looked around is shown as a read is: the model read its output, not you.
    let quiet = !failed && (is_exploring(*kind) || *looks);

    let mut head = tool_head(title, *kind, *status);
    if !detail.is_empty() {
        head.push(Span::styled(detail.clone(), dim));
    }
    let mut note = Vec::new();
    if quiet && !expanded && !out.is_empty() {
        let n = out.len();
        note.push(format!("{n} {}", if n == 1 { "line" } else { "lines" }));
    }
    if let Some(t) = took {
        note.push(took_label(*t));
    }
    if !note.is_empty() {
        head.push(Span::styled(format!(" · {}", note.join(" · ")), dim));
    }
    let mut lines = vec![Line::from(head)];
    lines.extend(subagent_lines(children, *status, expanded));

    if out.is_empty() || (quiet && !expanded) {
        return lines;
    }
    let tail = failed || *kind == Some(ToolKind::Execute);
    let (shown, hidden): (&[&str], Option<String>) = if expanded || out.len() <= TOOL_PREVIEW_LINES
    {
        (&out, None)
    } else if tail {
        let skipped = out.len() - TOOL_PREVIEW_LINES;
        (&out[skipped..], Some(format!("… {skipped} earlier lines")))
    } else {
        let more = out.len() - TOOL_PREVIEW_LINES;
        (
            &out[..TOOL_PREVIEW_LINES],
            Some(format!("… {more} more lines")),
        )
    };
    // Lines left out are counted where they were: above the end of a command's output, below the start of the rest.
    let mut body: Vec<Line<'static>> = Vec::new();
    if let (true, Some(h)) = (tail, &hidden) {
        body.push(Line::styled(h.clone(), dim));
    }
    // A preview is drawn dim, as it is a glimpse; the whole output in the terminal's own colour.
    let style = if expanded { Style::default() } else { dim };
    body.extend(shown.iter().map(|l| Line::styled(l.to_string(), style)));
    if let (false, Some(h)) = (tail, hidden) {
        body.push(Line::styled(h, dim));
    }
    for (i, mut line) in body.into_iter().enumerate() {
        line.spans
            .insert(0, Span::styled(if i == 0 { "  └ " } else { "    " }, dim));
        lines.push(line);
    }
    lines
}

/// How many lines of a change are shown before Ctrl+O shows all of it.
const DIFF_PREVIEW_LINES: usize = 12;

/// A change to a file under its call: each line with its number, added lines green, removed ones red.
fn diff_lines(change: &crate::diff::Change, expanded: bool) -> Vec<Line<'static>> {
    use crate::diff::Tag;
    let dim = fg(theme().dim);
    let width = change
        .lines
        .iter()
        .filter_map(|l| l.number)
        .max()
        .unwrap_or(1)
        .to_string()
        .len();
    let total = change.lines.len();
    let shown = if expanded {
        total
    } else {
        total.min(DIFF_PREVIEW_LINES)
    };
    let mut lines: Vec<Line<'static>> = change.lines[..shown]
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let lead = Span::styled(if i == 0 { "  └ " } else { "    " }, dim);
            let number = l
                .number
                .map(|n| format!("{n:>width$} "))
                .unwrap_or_else(|| format!("{:>width$} ", ""));
            let (mark, style) = match l.tag {
                Tag::Added => ("+", fg(theme().added)),
                Tag::Removed => ("-", fg(theme().removed)),
                Tag::Same => (" ", dim),
                Tag::Gap => ("⋮", dim),
            };
            Line::from(vec![
                lead,
                Span::styled(number, dim),
                Span::styled(format!("{mark} {}", clean(&l.text)), style),
            ])
        })
        .collect();
    if shown < total {
        lines.push(Line::from(vec![
            Span::styled("    ", dim),
            Span::styled(format!("… {} more lines", total - shown), dim),
        ]));
    }
    lines
}

/// Whether a call only looks around: reads a file, searches or fetches.
fn is_exploring(kind: Option<ToolKind>) -> bool {
    matches!(
        kind,
        Some(ToolKind::Read | ToolKind::Search | ToolKind::Fetch)
    )
}

/// A call's mark and title: the verb in bold, or a command after `$`.
fn tool_head(title: &str, kind: Option<ToolKind>, status: ToolCallStatus) -> Vec<Span<'static>> {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let title = clean(title);
    let mut head = vec![match status {
        ToolCallStatus::Pending | ToolCallStatus::InProgress => {
            Span::styled("◐ ", fg(theme().warning))
        }
        ToolCallStatus::Failed => Span::styled("✗ ", fg(theme().error)),
        ToolCallStatus::Completed => Span::styled("• ", fg(theme().success)),
    }];
    if kind == Some(ToolKind::Execute) {
        head.push(Span::styled(format!("$ {title}"), bold));
    } else {
        match title.split_once(' ') {
            Some((verb, rest)) => {
                head.push(Span::styled(verb.to_string(), bold));
                head.push(Span::raw(format!(" {rest}")));
            }
            None => head.push(Span::styled(title, bold)),
        }
    }
    head
}

fn took_label(t: std::time::Duration) -> String {
    if t.as_millis() < 1000 {
        format!("{}ms", t.as_millis())
    } else {
        format!("{:.1}s", t.as_secs_f64())
    }
}

/// A thought: whole, as it was written, or on one line that does not grow as it streams, so what is under it
/// stays put. Being written, the line names its latest finished sentence; written, its first.
fn thought_lines(
    text: &str,
    whole: bool,
    live: bool,
    head: Option<&str>,
    width: u16,
) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    if whole {
        return plain(text, dim.add_modifier(Modifier::ITALIC));
    }
    let (mark, label, head) = if live {
        (
            Span::styled("◐ ", fg(theme().warning)),
            "Thinking",
            head.map(str::to_string),
        )
    } else {
        (
            Span::styled("▸ ", fg(theme().success)),
            "Thought",
            headline(text, true),
        )
    };
    let mut spans = vec![mark, Span::styled(label, dim)];
    match head {
        Some(h) => {
            spans.push(Span::styled(": ", dim));
            spans.push(Span::styled(h, dim.add_modifier(Modifier::ITALIC)));
        }
        None if live => spans.push(Span::styled("…", dim)),
        None => {}
    }
    vec![cut_line(spans, width as usize)]
}

/// What a thought is about, in one sentence: a heading the model set in bold (`**Reading the tests**`) or else a
/// sentence of it, Markdown marks taken out. `done` asks for the first; otherwise the latest finished one, a
/// sentence counting as finished once whitespace follows its `.`, `!` or `?`, so a file name or a version number
/// is not cut. `None` when there is none.
fn headline(text: &str, done: bool) -> Option<String> {
    let text = clean(text);
    let headings: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("**")?.strip_suffix("**"))
        .filter(|h| !h.trim().is_empty())
        .collect();
    let picked = if done {
        headings.first()
    } else {
        headings.last()
    };
    if let Some(h) = picked {
        return Some(h.trim().to_string());
    }
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let flat = flat.replace("**", "");
    let mut sentences = Vec::new();
    let mut start = 0;
    let chars: Vec<(usize, char)> = flat.char_indices().collect();
    for (k, &(at, c)) in chars.iter().enumerate() {
        if matches!(c, '.' | '!' | '?') && chars.get(k + 1).is_some_and(|(_, n)| *n == ' ') {
            sentences.push(flat[start..at + c.len_utf8()].trim());
            start = at + c.len_utf8();
        }
    }
    let rest = flat[start..].trim();
    if done {
        return sentences
            .first()
            .copied()
            .or((!rest.is_empty()).then_some(rest))
            .map(str::to_string);
    }
    // While it is written, a last sentence that ends the text may still grow (`3.` of `3.5`), so it waits.
    sentences.last().map(|s| s.to_string())
}

/// Calls that only looked around, on one line: what they looked at, counted. While one runs it shows under the
/// line; opened, each call and the thoughts between them do.
fn explored_lines(entries: &[Entry], open: bool, thoughts: bool) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let running = |e: &Entry| {
        matches!(
            e,
            Entry::Tool {
                status: ToolCallStatus::Pending | ToolCallStatus::InProgress,
                ..
            }
        )
    };
    let busy = entries.iter().any(running);
    let mut head = vec![
        if busy {
            Span::styled("◐ ", fg(theme().warning))
        } else {
            Span::styled(if open { "▾ " } else { "▸ " }, fg(theme().success))
        },
        Span::styled(if busy { "Exploring" } else { "Explored" }, bold),
        Span::raw(format!(" {}", groups::exploring_counts(entries))),
    ];
    let took: Option<std::time::Duration> = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Tool { took, .. } => Some(*took),
            _ => None,
        })
        .sum();
    if let (false, Some(t)) = (busy, took) {
        head.push(Span::styled(format!(" · {}", took_label(t)), dim));
    }
    let mut lines = vec![Line::from(head)];
    let shown: Vec<&Entry> = if open {
        entries.iter().collect()
    } else {
        entries.iter().filter(|e| running(e)).take(1).collect()
    };
    let mut first = true;
    let mut prefix = || {
        let p = if first { "  └ " } else { "    " };
        first = false;
        Span::styled(p, dim)
    };
    for e in shown {
        match e {
            Entry::Tool {
                title,
                kind,
                status,
                output,
                took,
                ..
            } => {
                let mut spans = vec![prefix()];
                let head = tool_head(title, *kind, *status);
                // A finished call needs no mark of its own: the group's says how it went.
                let skip = usize::from(*status == ToolCallStatus::Completed);
                spans.extend(head.into_iter().skip(skip));
                let n = clean(output).lines().count();
                let mut note = Vec::new();
                if n > 0 {
                    note.push(format!("{n} {}", if n == 1 { "line" } else { "lines" }));
                }
                if let Some(t) = took {
                    note.push(took_label(*t));
                }
                if !note.is_empty() {
                    spans.push(Span::styled(format!(" · {}", note.join(" · ")), dim));
                }
                lines.push(Line::from(spans));
            }
            // Thoughts between the calls read as their first sentence, unless Ctrl+T shows them whole.
            Entry::Thought(t) if thoughts => {
                for l in clean(t).lines().filter(|l| !l.trim().is_empty()) {
                    lines.push(Line::from(vec![
                        prefix(),
                        Span::styled(l.to_string(), dim.add_modifier(Modifier::ITALIC)),
                    ]));
                }
            }
            Entry::Thought(t) => {
                if let Some(h) = headline(t, true) {
                    lines.push(Line::from(vec![
                        prefix(),
                        Span::styled(h, dim.add_modifier(Modifier::ITALIC)),
                    ]));
                }
            }
            _ => {}
        }
    }
    lines
}

/// A finished turn's work on one line: how many steps, what they did, and how long the turn ran when this TUI ran
/// it. A click opens it.
fn steps_lines(entries: &[Entry], open: bool, took: Option<Duration>) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    let steps = entries
        .iter()
        .filter(|e| {
            matches!(e, Entry::Tool { .. } | Entry::Thought(_) | Entry::Agent(_))
                && !matches!(
                    e,
                    Entry::Tool {
                        kind: Some(ToolKind::Think),
                        subagent: false,
                        ..
                    }
                )
        })
        .count();
    vec![Line::from(vec![
        Span::styled(if open { "▾ " } else { "▸ " }, fg(theme().success)),
        Span::styled(
            format!("{steps} {}", if steps == 1 { "step" } else { "steps" }),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" · {}", groups::work_counts(entries)), dim),
        // A turn under a second, as only a test's is, says nothing worth a place on the line.
        Span::styled(
            took.filter(|t| t.as_secs() > 0)
                .map(|t| format!(" · {}", turn_label(t)))
                .unwrap_or_default(),
            dim,
        ),
    ])]
}

/// The marks the line over the input turns through while a turn runs, one every `SPIN_EVERY`.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub const SPIN_EVERY: Duration = Duration::from_millis(100);

/// The line over the input while a turn runs, so a long step does not look stuck: a mark that keeps turning, what
/// the turn is doing, how long it has run, and about how many tokens the model has written, counted as four
/// characters each since the provider says how many only once the turn ends.
fn activity_line(app: &App, width: u16) -> Line<'static> {
    let dim = fg(theme().dim);
    let accent = fg(theme().warning);
    let since = app.turn_started();
    let asking = app.permission.is_some();
    let mark = match since {
        // A question waits for you, not for the model: nothing turns.
        _ if asking => "?",
        Some(t) => {
            SPINNER[(t.elapsed().as_millis() / SPIN_EVERY.as_millis()) as usize % SPINNER.len()]
        }
        None => SPINNER[0],
    };
    let mut details = Vec::new();
    if let Some(t) = since {
        details.push(turn_label(t.elapsed()));
    }
    if app.turn_out > 0 {
        details.push(format!("↓ ~{} tokens", tokens(app.turn_out as u64 / 4)));
    }
    let mut spans = vec![
        Span::styled(format!("{mark} "), accent),
        Span::styled(format!("{}…", doing(&app.entries, asking)), accent),
    ];
    if !details.is_empty() {
        spans.push(Span::styled(format!(" ({})", details.join(" · ")), dim));
    }
    cut_line(spans, width as usize)
}

/// What the running turn does now, read from its last entries: waits for an answer to a question, runs a call,
/// waits for its subagents, thinks, writes, or only works between them.
fn doing(entries: &[Entry], asking: bool) -> String {
    if asking {
        return "Waiting for your answer".into();
    }
    let start = entries
        .iter()
        .rposition(|e| matches!(e, Entry::User(_)))
        .map_or(0, |u| u + 1);
    let turn = &entries[start..];
    let running = |e: &&Entry| {
        matches!(
            e,
            Entry::Tool {
                status: ToolCallStatus::Pending | ToolCallStatus::InProgress,
                ..
            }
        )
    };
    let call = turn.iter().rev().filter(running).find_map(|e| match e {
        Entry::Tool {
            title,
            kind,
            subagent: false,
            ..
        } => Some((title, *kind)),
        _ => None,
    });
    let subagents = turn
        .iter()
        .filter(running)
        .filter(|e| e.is_subagent())
        .count();
    match (call, turn.last()) {
        (Some((title, kind)), _) => {
            let title = clean(title);
            let title = title.lines().next().unwrap_or_default().trim();
            match kind {
                Some(ToolKind::Execute) => format!("Running {title}"),
                _ => title.to_string(),
            }
        }
        _ if subagents == 1 => "Waiting for a subagent".into(),
        _ if subagents > 1 => format!("Waiting for {subagents} subagents"),
        (None, Some(Entry::Thought(_))) => "Thinking".into(),
        (None, Some(Entry::Agent(_))) => "Writing".into(),
        _ => "Working".into(),
    }
}

/// A bar at the right edge of `area` when the text is longer than it: where the rows on screen sit among all
/// `total` of them, `up` rows from the bottom. It takes the column the inset keeps clear of text.
fn draw_scrollbar(buf: &mut Buffer, area: Rect, total: usize, up: usize) {
    let height = area.height as usize;
    if total <= height || height == 0 || area.width == 0 {
        return;
    }
    let top = total - height - up.min(total - height);
    let thumb = (height * height / total).clamp(1, height);
    let start = top * (height - thumb) / (total - height);
    let x = area.x + area.width - 1;
    for r in 0..height {
        let (symbol, style) = if (start..start + thumb).contains(&r) {
            ("┃", Style::default().fg(Color::Gray))
        } else {
            ("│", Style::default().fg(Color::Rgb(60, 60, 66)))
        };
        buf[(x, area.y + r as u16)]
            .set_symbol(symbol)
            .set_style(style);
    }
}

/// How long a turn ran, to the second: "45s", "3m 12s", "1h 5m".
fn turn_label(t: Duration) -> String {
    let s = t.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// Most of a running subagent's calls shown under its title; the earlier ones are counted.
const SUBAGENT_RECENT: usize = 3;

/// A subagent's own calls under its call: the last few while it works, a count once it is done, all of them with
/// Ctrl+O.
fn subagent_lines(
    children: &[crate::app::SubCall],
    status: ToolCallStatus,
    expanded: bool,
) -> Vec<Line<'static>> {
    if children.is_empty() {
        return Vec::new();
    }
    let dim = fg(theme().dim);
    let running = matches!(status, ToolCallStatus::Pending | ToolCallStatus::InProgress);
    if !running && !expanded {
        let n = children.len();
        let calls = if n == 1 { "call" } else { "calls" };
        return vec![Line::styled(format!("  ⎿ {n} tool {calls}"), dim)];
    }
    let skip = if expanded {
        0
    } else {
        children.len().saturating_sub(SUBAGENT_RECENT)
    };
    let mut lines = Vec::new();
    if skip > 0 {
        lines.push(Line::styled(format!("  ⎿ … {skip} earlier"), dim));
    }
    for c in &children[skip..] {
        let mark = match c.status {
            ToolCallStatus::Pending | ToolCallStatus::InProgress => {
                Span::styled("◐ ", fg(theme().warning))
            }
            ToolCallStatus::Failed => Span::styled("✗ ", fg(theme().error)),
            ToolCallStatus::Completed => Span::styled("✓ ", dim),
        };
        lines.push(Line::from(vec![
            Span::styled("  ⎿ ", dim),
            mark,
            Span::raw(clean(&c.title)),
        ]));
    }
    lines
}

/// A subagent on one row: its mark, its name and task, and on the right how far it got. The first row of a list
/// heads it with how many there are; Ctrl+O lists each one's calls under its row. Its whole work opens with a
/// click or `/agents`.
fn subagent_row(e: &Entry, place: &Place, expanded: bool, width: u16) -> Vec<Line<'static>> {
    let Entry::Tool {
        title,
        status,
        took,
        children,
        ..
    } = e
    else {
        return Vec::new();
    };
    let dim = fg(theme().dim);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let width = width as usize;
    let mut lines = Vec::new();
    if let Some((n, working, waiting)) = place.head {
        let mut head = vec![Span::styled(
            if n == 1 {
                "1 subagent".to_string()
            } else {
                format!("{n} subagents")
            },
            bold,
        )];
        let mut note = String::new();
        if working > 0 {
            note.push_str(&format!(" · {working} working"));
        }
        if waiting > 0 {
            note.push_str(&format!(" · {waiting} waiting"));
        }
        note.push_str(" · click one to see its work");
        head.push(Span::styled(note, dim));
        lines.push(cut_line(head, width));
    }
    let running = *status == ToolCallStatus::InProgress;
    let mark = match status {
        ToolCallStatus::Pending => Span::styled("◌ ", dim),
        ToolCallStatus::InProgress => Span::styled("◐ ", fg(theme().warning)),
        ToolCallStatus::Failed => Span::styled("✗ ", fg(theme().error)),
        ToolCallStatus::Completed => Span::styled("✓ ", fg(theme().success)),
    };
    let branch = if place.last { "└ " } else { "├ " };

    let mut right = Vec::new();
    let n = children.len();
    if n > 0 {
        right.push(format!("{n} {}", if n == 1 { "call" } else { "calls" }));
    }
    if *status == ToolCallStatus::Pending {
        right.push("waiting".into());
    } else if running {
        if let Some(s) = place.secs {
            right.push(clock(s));
        }
        // The latest call last, so a narrow row cuts it before the count and the time.
        match children.last() {
            Some(c) => right.push(clean(&c.title)),
            None => right.push("starting".into()),
        }
    } else if let Some(t) = took {
        right.push(if t.as_millis() < 1000 {
            format!("{}ms", t.as_millis())
        } else if t.as_secs() < 60 {
            format!("{:.1}s", t.as_secs_f64())
        } else {
            clock(t.as_secs())
        });
    }
    let title = clean(title);
    let (name, task) = match title.split_once(" · ") {
        Some((n, t)) => (n.to_string(), t.to_string()),
        None => (title.clone(), String::new()),
    };
    // The right side takes at most half the row; the name and then the task are cut to what is left.
    let lead = 2 + 2 + 2;
    let mut right = cut(&right.join(" · "), width / 2);
    // Too narrow for both sides with space between: the row keeps the name.
    if lead + right.chars().count() + 2 > width {
        right.clear();
    }
    let room_left =
        width.saturating_sub(lead + right.chars().count() + 2 * usize::from(!right.is_empty()));
    let name = cut(&name, room_left);
    // A task cut to its ellipsis alone says nothing; it is left out.
    let room_task = room_left.saturating_sub(name.chars().count() + 1);
    let task = if room_task < 2 {
        String::new()
    } else {
        cut(&task, room_task)
    };
    let used = lead
        + name.chars().count()
        + if task.is_empty() {
            0
        } else {
            1 + task.chars().count()
        };
    let fill = width.saturating_sub(used + right.chars().count()).max(1);
    let mut row = vec![
        Span::styled(format!("  {branch}"), dim),
        mark,
        Span::styled(name, bold),
    ];
    if !task.is_empty() {
        row.push(Span::raw(format!(" {task}")));
    }
    if !right.is_empty() {
        row.push(Span::raw(" ".repeat(fill)));
        row.push(Span::styled(right, dim));
    }
    lines.push(Line::from(row));

    if expanded {
        let under = if place.last { "      " } else { "  │   " };
        for l in subagent_lines(children, *status, true) {
            let mut spans = vec![Span::styled(under, dim)];
            spans.extend(l.spans);
            lines.push(Line::from(spans));
        }
    }
    lines
}

/// Seconds as a subagent's row shows them: `42s`, `3m 05s`.
fn clock(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// `spans` in at most `width` columns: the span that crosses the edge is cut and the rest are left out.
fn cut_line(spans: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let mut out = Vec::new();
    let mut room = width;
    for s in spans {
        let n = s.content.chars().count();
        if n <= room {
            room -= n;
            out.push(s);
        } else {
            out.push(Span::styled(cut(&s.content, room), s.style));
            break;
        }
    }
    Line::from(out)
}

/// The messages waiting for the turn to end, one line each, the oldest first; at most three, then how many more.
fn queued_lines(queued: &[String]) -> Vec<Line<'static>> {
    const SHOWN: usize = 3;
    let dim = fg(theme().dim);
    let mut lines: Vec<Line> = queued
        .iter()
        .take(SHOWN)
        .map(|q| {
            let first = q.lines().next().unwrap_or_default();
            let more = if q.contains('\n') { " …" } else { "" };
            Line::from(vec![
                Span::styled(" ↳ after the turn: ", dim),
                Span::raw(format!("{}{more}", clean(first))),
            ])
        })
        .collect();
    if queued.len() > SHOWN {
        lines.push(Line::styled(
            format!(" ↳ and {} more", queued.len() - SHOWN),
            dim,
        ));
    }
    lines
}

/// Rows the input grows to before it scrolls.
const INPUT_ROWS: usize = 6;

/// The input's text in rows of at most `width` columns, a line too long for one going on in the next, and the row
/// and column of the cursor (`cursor` counts characters). The cursor at the end of a full row starts the next one,
/// so that it is always seen.
fn input_rows(text: &str, cursor: usize, width: usize) -> (Vec<String>, (usize, usize)) {
    let width = width.max(1);
    let (mut rows, mut row, mut col) = (vec![String::new()], 0, 0);
    let mut at = None;
    for (i, c) in text.chars().enumerate() {
        if i == cursor {
            at = Some((row, col));
        }
        if c == '\n' {
            rows.push(String::new());
            (row, col) = (row + 1, 0);
            continue;
        }
        let w = Span::raw(c.to_string()).width();
        if col + w > width && col > 0 {
            rows.push(String::new());
            (row, col) = (row + 1, 0);
            if i == cursor {
                at = Some((row, 0));
            }
        }
        rows[row].push(c);
        col += w;
    }
    let at = at.unwrap_or_else(|| {
        if col >= width {
            rows.push(String::new());
            (row + 1, 0)
        } else {
            (row, col)
        }
    });
    (rows, at)
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    // The input has borders above and below only, so its text has the whole width.
    let (input_text, cursor_at) = input_rows(
        &app.composer.input,
        app.composer.cursor,
        area.width as usize,
    );
    let input_lines = input_text.len().clamp(1, INPUT_ROWS) as u16;
    // The question with what it is about and its numbered answers, inside a frame; it may take up to half the
    // screen, so the transcript above it stays in sight.
    let permission = app.permission.as_ref().map(|p| {
        let room = (area.height / 2).saturating_sub(2).max(6) as usize;
        permission_lines(p, area.width.saturating_sub(2), room)
    });
    let permission_height = permission.as_ref().map_or(0, |l| l.len() as u16 + 2);
    let waiting = queued_lines(&app.queued);
    let [main, perm, queue, doing, input, status] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(permission_height),
        Constraint::Length(waiting.len() as u16),
        Constraint::Length(u16::from(app.busy())),
        Constraint::Length(input_lines + 2),
        Constraint::Length(2),
    ])
    .areas(area);

    // Only the entries that reach the screen are drawn.
    let up = match &app.page {
        Page::Subagent(v) => {
            app.targets.borrow_mut().clear();
            draw_subagent(f.buffer_mut(), main, app, v)
        }
        Page::Job(v) => {
            app.targets.borrow_mut().clear();
            (draw_job(f.buffer_mut(), main, app, v), None)
        }
        Page::Transcript => {
            let mut cache = app.draw_cache.borrow_mut();
            cache.thoughts = app.show_thoughts;
            cache.live = app.busy();
            let rows = cache.update(
                &app.entries,
                main.width,
                app.expand_tools,
                &app.open,
                Some(app.busy()),
                &app.turn_took,
            );
            let total: usize = rows.iter().sum();
            let before = app.drawn_rows.replace(total);
            let height = main.height as usize;
            let up = match held(app, &cache) {
                Some((at, row)) => hold(total, at, row, height),
                None => settle_scroll(app.scroll_up.get(), before, total, height),
            };
            app.scroll_up.set(up);
            let (first, skip) = window(&rows, main.height as usize, up);
            draw_transcript(f.buffer_mut(), main, &cache.drawn, first, skip);
            *app.targets.borrow_mut() = cache.targets(first, skip, main.height as usize);
            (up, Some((main, total)))
        }
    };
    let (up, bar) = up;
    app.transcript.set(main);
    if let Some(sel) = app.selection {
        let text = select(f.buffer_mut(), main, sel.anchor, sel.head);
        if sel.copy {
            *app.copied.borrow_mut() = Some(text);
        }
    }
    // Drawn after the selection is read, so copied text never takes the bar with it.
    if let Some((area, total)) = bar {
        draw_scrollbar(f.buffer_mut(), area, total, up);
    }
    let keys = crate::keys::current();
    if up > 0 && main.height > 0 {
        let bar = Rect::new(main.x, main.y + main.height - 1, main.width, 1);
        let latest = match keys.label(Action::ScrollBottom) {
            Some(k) => format!(" ↓ Jump to latest · {k} "),
            None => " ↓ Jump to latest ".to_string(),
        };
        f.render_widget(
            Paragraph::new(Line::styled(
                if !matches!(app.page, Page::Transcript) {
                    " Jump to latest · End ".to_string()
                } else {
                    latest
                },
                Style::default().add_modifier(Modifier::REVERSED),
            ))
            .alignment(Alignment::Center),
            bar,
        );
    }

    if let Some(text) = permission {
        f.render_widget(
            Paragraph::new(text).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(fg(theme().permission)),
            ),
            perm,
        );
    }

    let dim = fg(theme().dim);
    f.render_widget(Paragraph::new(waiting), queue);
    if app.busy() {
        f.render_widget(Paragraph::new(activity_line(app, doing.width)), doing);
    }
    let menu = app.menu();
    let search_hint = app
        .search
        .as_ref()
        .map(|s| s.hint(keys.label(Action::HistorySearch).as_deref()));
    // What the keys bound to them do during a turn, for those that have one.
    let working = [
        (Action::Send, "adds to the turn"),
        (Action::Queue, "sends after it"),
        (Action::Stop, "stops"),
    ]
    .iter()
    .filter_map(|(a, what)| keys.label(*a).map(|k| format!("{k} {what}")))
    .collect::<Vec<_>>()
    .join(" · ");
    let working = format!(" {working} ");
    let hint = if app.sub_view().is_some() {
        " subagent · ←→ others · ↑ back · ↓ list · PgUp PgDn scroll · Esc Esc stop "
    } else if app.job_view().is_some() {
        " background command · ↑ back · ↓ list · PgUp PgDn scroll · Esc Esc stop "
    } else if let Some(h) = &search_hint {
        h.as_str()
    } else if menu.first().is_some_and(|i| i.sigil == '@') {
        " ↑↓ choose · Tab or Enter put it in · Esc close "
    } else if !menu.is_empty() {
        " ↑↓ choose · Tab complete · Enter run · Esc close "
    } else if app.busy() {
        working.as_str()
    } else if app.composer.pastes.shown_in(&app.composer.input) {
        " message · paste again to expand "
    } else {
        " message "
    };
    let mut block = Block::default()
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_style(dim)
        .title(Span::styled(hint, dim));
    if let Some((note, _)) = &app.flash {
        block = block.title(Line::styled(format!(" {note} "), fg(theme().success)).right_aligned());
    }
    let inner = block.inner(input);
    // The rows around the cursor, when there are more than fit.
    let (row, col) = cursor_at;
    let first = row.saturating_sub(inner.height.saturating_sub(1) as usize);
    let shown: Vec<Line> = input_text
        .into_iter()
        .skip(first)
        .take(inner.height as usize)
        .map(Line::raw)
        .collect();
    f.render_widget(Paragraph::new(shown).block(block), input);
    if app.permission.is_none() {
        f.set_cursor_position(Position::new(
            inner.x + (col as u16).min(inner.width.saturating_sub(1)),
            inner.y + ((row - first) as u16).min(inner.height.saturating_sub(1)),
        ));
    }

    if !menu.is_empty() {
        draw_menu(
            f.buffer_mut(),
            main,
            input,
            &menu,
            app.composer.menu_selected,
            app.composer.menu_first,
        );
    }
    // A permission question wins over a picker: the picker waits under it.
    if app.top() == Top::Picker {
        draw_picker(f, area, &app.picker, &app.picker_rows);
    }
    if let (Top::Question, Some(q)) = (app.top(), &app.question) {
        draw_question(f, area, q);
    }

    let [first_line, second_line] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(status);
    let width = status.width as usize;
    // First line: the folder and branch, and the session's title on the right.
    let title: String = app
        .title
        .as_deref()
        .map(|t| t.chars().take(40).collect())
        .unwrap_or_default();
    let place_room = width.saturating_sub(title.chars().count() + 2);
    let mut place = home_relative(&app.cwd);
    if let Some(b) = &app.branch {
        place = format!("{place} ({b})");
    }
    f.render_widget(
        Paragraph::new(Line::styled(fit_path(&place, place_room), dim)),
        first_line,
    );
    f.render_widget(
        Paragraph::new(Line::styled(title, dim)).alignment(Alignment::Right),
        first_line,
    );
    // Second line: context and tokens on the left, the model and mode on the right.
    let mut left = Vec::new();
    if let Some((used, size)) = app.context {
        left.push(context_label(used, size));
    }
    if app.tokens != (0, 0) {
        left.push(format!(
            "↑{} ↓{}",
            tokens(app.tokens.0),
            tokens(app.tokens.1)
        ));
    }
    if let Some(read) = app.cache_read {
        left.push(cache_label(read, app.tokens.0));
    }
    if let Some(c) = &app.cost {
        left.push(cost_label(c));
    }
    if let Some(jobs) = crate::jobs::status_label(&app.jobs) {
        left.push(format!("{jobs} · /jobs"));
    }
    // The thinking level is shown once it is set, next to the model it applies to.
    let thinking = match app.thinking.as_str() {
        "" | "default" => String::new(),
        level => format!("thinking {level}"),
    };
    let right: Vec<&str> = [
        crate::app::model_label(&app.model),
        thinking.as_str(),
        app.mode.as_str(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect();
    f.render_widget(
        Paragraph::new(Line::styled(left.join(" · "), dim)),
        second_line,
    );
    f.render_widget(
        Paragraph::new(Line::styled(right.join(" · "), dim)).alignment(Alignment::Right),
        second_line,
    );
}

/// A subagent's work in `area`: a heading row with its name and task, then its transcript, scrolled as the main
/// one is. Returns the rows scrolled up from the bottom and, for the scrollbar, where its text is and its rows.
fn draw_subagent(
    buf: &mut Buffer,
    area: Rect,
    app: &App,
    v: &crate::app::SubView,
) -> (usize, Option<(Rect, usize)>) {
    let dim = fg(theme().dim);
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let title = clean(&v.title);
    let mut spans = vec![Span::styled(
        title,
        Style::default().add_modifier(Modifier::BOLD),
    )];
    // Where it is among the session's subagents, which ← and → go through.
    let calls: Vec<&str> = app
        .entries
        .iter()
        .filter_map(|e| match e {
            Entry::Tool {
                id, subagent: true, ..
            } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    if let (Some(at), n @ 2..) = (calls.iter().position(|c| *c == v.call), calls.len()) {
        spans.push(Span::styled(format!(" · {} of {n}", at + 1), dim));
    }
    spans.push(Span::styled(" · ↑ back", dim));
    if let Some(n) = &v.note {
        if !v.entries.is_empty() {
            spans.push(Span::styled(format!(" · {n}"), dim));
        }
    }
    Paragraph::new(cut_line(spans, head.width as usize)).render(head, buf);
    if v.entries.is_empty() {
        let note = v.note.as_deref().unwrap_or_default();
        Paragraph::new(Line::styled(note.to_string(), dim)).render(body, buf);
        return (0, None);
    }
    let mut cache = app.sub_cache.borrow_mut();
    cache.thoughts = app.show_thoughts;
    cache.live = app.entries.iter().any(|e| {
        matches!(e, Entry::Tool { id, status: ToolCallStatus::Pending | ToolCallStatus::InProgress, .. }
            if *id == v.call)
    });
    // A subagent's work is what this view is opened to see, so it is not folded.
    let rows = cache.update(
        &v.entries,
        body.width,
        app.expand_tools,
        &app.open,
        None,
        &HashMap::new(),
    );
    let total: usize = rows.iter().sum();
    let before = app.sub_rows.replace(total);
    let height = body.height as usize;
    // A click is placed by its row in the whole area, which starts with the heading.
    let heading = (body.y - area.y) as usize;
    let up = match held(app, &cache) {
        Some((at, row)) => hold(total, at, row.saturating_sub(heading), height),
        None => settle_scroll(app.sub_scroll.get(), before, total, height),
    };
    app.sub_scroll.set(up);
    let (first, skip) = window(&rows, height, up);
    draw_transcript(buf, body, &cache.drawn, first, skip);
    let mut targets = vec![None; heading];
    targets.extend(cache.targets(first, skip, height));
    *app.targets.borrow_mut() = targets;
    (up, Some((body, total)))
}

/// A background command's output in `area`: a heading row with its id, command and how it stands, then the
/// output's last lines, scrolled as the transcript is. Returns the rows scrolled up from the bottom.
fn draw_job(buf: &mut Buffer, area: Rect, app: &App, v: &crate::jobs::JobView) -> usize {
    let dim = fg(theme().dim);
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let job = app.jobs.iter().find(|j| j.id == v.id);
    let mut spans = vec![Span::styled(
        v.id.clone(),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if let Some(j) = job {
        spans.push(Span::raw(format!(
            " {}",
            clean(&crate::jobs::first_line(&j.command))
        )));
        spans.push(Span::styled(format!(" · {}", crate::jobs::state(j)), dim));
    }
    spans.push(Span::styled(" · ↑ back", dim));
    Paragraph::new(cut_line(spans, head.width as usize)).render(head, buf);
    if v.lines.is_empty() {
        let note = v.note.as_deref().unwrap_or_default();
        Paragraph::new(Line::styled(note.to_string(), dim)).render(body, buf);
        return 0;
    }
    let lines: Vec<Line> = v.lines.iter().map(|l| Line::raw(l.as_str())).collect();
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = text.line_count(body.width);
    let height = body.height as usize;
    let before = app.sub_rows.replace(total);
    let up = settle_scroll(app.sub_scroll.get(), before, total, height);
    app.sub_scroll.set(up);
    let top = total.saturating_sub(height + up).min(u16::MAX as usize) as u16;
    text.scroll((top, 0)).render(body, buf);
    up
}

/// `s` in at most `room` columns, ending in an ellipsis when it was cut. Counts chars, which is the width of
/// the banner's own text.
fn cut(s: &str, room: usize) -> String {
    if s.chars().count() <= room {
        return s.to_string();
    }
    if room == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(room.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Marks the cells from `a` to `b` in reading order, as a terminal's own selection does, and returns their text:
/// a line per row without the spaces at its end. A wide character fills two cells and is taken once.
fn select(buf: &mut Buffer, area: Rect, a: Position, b: Position) -> String {
    let (start, end) = if (a.y, a.x) <= (b.y, b.x) {
        (a, b)
    } else {
        (b, a)
    };
    let right = area.x + area.width;
    let mut rows = Vec::new();
    for y in start.y.max(area.y)..=end.y.min(area.bottom().saturating_sub(1)) {
        let from = if y == start.y { start.x } else { area.x };
        let to = if y == end.y { end.x + 1 } else { right }.min(right);
        let mut line = String::new();
        let mut covered = 0;
        for x in from..to {
            let cell = &mut buf[(x, y)];
            cell.set_style(theme().selection_style());
            if covered > 0 {
                covered -= 1;
                continue;
            }
            let symbol = cell.symbol();
            line.push_str(symbol);
            covered = Span::raw(symbol).width().saturating_sub(1);
        }
        rows.push(line.trim_end().to_string());
    }
    rows.join("\n").trim_end().to_string()
}

/// The command list, on a panel just above the input: the name with what it takes, then what it does. The
/// selected row is marked; a count shows when more rows than fit match.
fn draw_menu(
    buf: &mut Buffer,
    main: Rect,
    input: Rect,
    items: &[crate::slash::Item],
    selected: usize,
    first: usize,
) {
    let selected = selected.min(items.len() - 1);
    let first = crate::slash::window(first, selected, items.len());
    let shown = crate::slash::VISIBLE.min(items.len());
    let more = items.len() > shown;
    let rows = (shown + usize::from(more)) as u16;
    let height = rows.min(input.y.saturating_sub(main.y));
    if height == 0 {
        return;
    }
    let area = Rect::new(input.x, input.y - height, input.width, height);
    let label = |i: &crate::slash::Item| match &i.args {
        Some(a) => format!("{}{} {a}", i.sigil, i.name),
        None => format!("{}{}", i.sigil, i.name),
    };
    // A path is shown as long as the row allows; a command's name and what it takes leave room for what it does,
    // up to half a wide row so a long MCP prompt's arguments are not cut where there is room for them.
    let widest = if items.iter().any(|i| i.sigil == '@') {
        (input.width as usize).saturating_sub(6).max(12)
    } else {
        (input.width as usize / 2).clamp(32, 48)
    };
    let column = items
        .iter()
        .map(|i| label(i).chars().count())
        .max()
        .unwrap_or(0)
        .clamp(12, widest);
    let p = theme();
    let dim = fg(theme().dim);
    let mut lines: Vec<Line<'static>> = items[first..first + shown]
        .iter()
        .enumerate()
        .map(|(row, item)| {
            let on = first + row == selected;
            let bg = if on { p.user } else { p.panel };
            let name = Style::default().bg(bg);
            let name = if on {
                name.add_modifier(Modifier::BOLD)
            } else {
                name
            };
            Line::from(vec![
                Span::styled(if on { " › " } else { "   " }, name),
                Span::styled(format!("{:<column$}", cut(&label(item), column)), name),
                Span::styled(format!("  {}", item.description), dim.bg(bg)),
            ])
        })
        .collect();
    if more {
        lines.push(Line::styled(
            format!("   ({}/{})", selected + 1, items.len()),
            dim,
        ));
    }
    let skip = lines.len().saturating_sub(height as usize);
    Clear.render(area, buf);
    // The panel and the selected row fill the full width, not just their text.
    buf.set_style(area, Style::default().bg(p.panel));
    if let Some(y) = (selected - first).checked_sub(skip) {
        let row = Rect::new(area.x, area.y + y as u16, area.width, 1);
        buf.set_style(row, Style::default().bg(p.user));
    }
    Paragraph::new(lines.split_off(skip)).render(area, buf);
}

/// The picker on top of the stack, in a window a quarter of the way down the screen: the path of pickers that
/// led to it, a search line, the list with group names, and a last line with an error, a question or the keys.
fn draw_picker(
    f: &mut Frame,
    area: Rect,
    stack: &[crate::picker::Screen],
    rows_drawn: &std::cell::Cell<usize>,
) {
    use crate::picker::{Kind, Line as L};
    let Some(s) = stack.last() else {
        return;
    };
    let p = theme();
    let dim = fg(theme().dim);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let shown = s.shown();
    let lines = s.lines(&shown);
    // Borders, the search line and the gap under it, and the last line.
    let chrome = 5usize;
    let room = (area.height as usize * 7 / 10)
        .saturating_sub(chrome)
        .max(3);
    let list_rows = if s.kind == Kind::Key {
        s.prompt.len().max(1)
    } else {
        lines.len().clamp(1, room)
    };
    rows_drawn.set(list_rows);
    let width = area.width.saturating_sub(4).min(84);
    let height = ((list_rows + chrome) as u16).min(area.height);
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height / 4).min(area.height - height);
    let rect = Rect::new(x, y, width, height);

    let path: Vec<&str> = stack.iter().map(|s| s.title.as_str()).collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(dim)
        .title(Span::styled(format!(" {} ", path.join(" › ")), bold))
        .title(Line::styled(" esc ", dim).right_aligned());
    let inner = block.inner(rect);
    Clear.render(rect, f.buffer_mut());
    block.render(rect, f.buffer_mut());
    if inner.height < 4 || inner.width < 4 {
        return;
    }

    let search = Rect::new(inner.x + 1, inner.y, inner.width - 2, 1);
    if s.kind == Kind::Key {
        draw_key_field(f, inner, s);
        return;
    }
    if s.query.is_empty() {
        Paragraph::new(Line::styled("Type to search", dim)).render(search, f.buffer_mut());
    } else {
        Paragraph::new(s.query.clone()).render(search, f.buffer_mut());
    }
    let typed = s.query.chars().count() as u16;
    f.set_cursor_position(Position::new(
        search.x + typed.min(search.width.saturating_sub(1)),
        search.y,
    ));

    let list = Rect::new(
        inner.x,
        inner.y + 2,
        inner.width,
        (inner.height - 3).min(list_rows as u16),
    );
    let selected = shown.get(s.selected).copied();
    if lines.is_empty() {
        let empty = if s.kind == Kind::Model && !s.query.trim().is_empty() {
            format!(
                "nothing matches · Enter uses “{}” as the model id",
                s.query.trim()
            )
        } else if s.loading {
            "loading…".into()
        } else if !s.query.is_empty() {
            "nothing matches".into()
        } else if s.kind == (Kind::Sessions { all: false }) {
            "no sessions in this folder · Tab lists all folders".into()
        } else if s.kind == Kind::Model {
            "no models listed · type a model id and press Enter".into()
        } else if s.kind == Kind::Rewind {
            "no message of yours to go back to".into()
        } else if s.kind == Kind::Branch {
            "no message of yours to branch at".into()
        } else {
            "nothing here yet".into()
        };
        Paragraph::new(Line::styled(
            cut(&format!("  {empty}"), list.width as usize),
            dim,
        ))
        .render(list, f.buffer_mut());
    }
    let first = s.scroll(list.height as usize);
    for (n, line) in lines
        .iter()
        .skip(first)
        .take(list.height as usize)
        .enumerate()
    {
        let row = Rect::new(list.x, list.y + n as u16, list.width, 1);
        let text = match *line {
            L::Group(i) => Line::styled(format!(" {}", s.rows[i].group), bold.fg(theme().accent)),
            L::Row(i) => {
                let r = &s.rows[i];
                if selected == Some(i) {
                    f.buffer_mut().set_style(row, Style::default().bg(p.user));
                }
                let doomed = s.confirm.as_deref() == Some(r.id.as_str());
                let title_style = if doomed {
                    fg(theme().error).add_modifier(Modifier::BOLD)
                } else if selected == Some(i) {
                    bold
                } else {
                    Style::default()
                };
                let mark = if r.current { " ● " } else { "   " };
                let width = row.width as usize;
                let detail = r.detail.chars().count();
                let title = cut(&r.title, width.saturating_sub(3 + detail + 2));
                let pad = width.saturating_sub(3 + title.chars().count() + detail + 1);
                Line::from(vec![
                    Span::styled(mark, fg(theme().success)),
                    Span::styled(title, title_style),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(r.detail.clone(), dim),
                ])
            }
        };
        Paragraph::new(text).render(row, f.buffer_mut());
    }

    let last = Rect::new(inner.x + 1, inner.y + inner.height - 1, inner.width - 2, 1);
    let line = if let Some(note) = &s.note {
        Line::styled(cut(note, last.width as usize), fg(theme().error))
    } else if s.confirm.is_some() {
        let what = match s.kind {
            Kind::Providers => "forgets the saved key",
            Kind::Jobs => "stops this command and what it started",
            _ => "deletes this session for good",
        };
        Line::styled(
            format!("Ctrl+D again {what} · any other key keeps it"),
            fg(theme().error),
        )
    } else if let Some(info) = &s.info {
        Line::styled(cut(info, last.width as usize), fg(theme().warning))
    } else {
        let mut hints = s.hints();
        if shown.len() > list.height as usize {
            hints = format!("{}/{} · {hints}", s.selected + 1, shown.len());
        }
        Line::styled(hints, dim)
    };
    Paragraph::new(line).render(last, f.buffer_mut());
}

/// The key field: the key as dots, never as itself, so neither the screen nor a drag-copy of it holds the key.
/// `text` in lines of at most `width` characters, broken between words where it can be.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let mut word = word.to_string();
            loop {
                let have = line.chars().count();
                let need = word.chars().count() + usize::from(have > 0);
                if have + need <= width {
                    if have > 0 {
                        line.push(' ');
                    }
                    line.push_str(&word);
                    break;
                }
                if have > 0 {
                    lines.push(std::mem::take(&mut line));
                    continue;
                }
                // A word longer than a line is cut where the line ends.
                let head: String = word.chars().take(width).collect();
                word = word.chars().skip(width).collect();
                lines.push(head);
                if word.is_empty() {
                    break;
                }
            }
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// The model's question on screen: a window in the middle with the question, its numbered choices and what each
/// means, and the row for the person's own answer, which becomes a field to type in.
fn draw_question(f: &mut Frame, area: Rect, asked: &crate::app::Asked) {
    let form = &asked.form;
    let Some(q) = form.question() else {
        return;
    };
    let dim = fg(theme().dim);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let width = area.width.saturating_sub(4).min(84);
    let text_width = width.saturating_sub(4) as usize;
    let mut question = wrap_words(&q.question, text_width);
    question.truncate(6);
    let rows = q.options.len() + 1;
    // Borders, the question, a gap, the rows, a gap and the keys.
    let height = ((question.len() + rows + 5) as u16).min(area.height);
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height / 4).min(area.height - height);
    let rect = Rect::new(x, y, width, height);

    let mut title = q.header.clone().unwrap_or_else(|| "Question".into());
    if form.questions.len() > 1 {
        title = format!("{title} · {} of {}", form.at + 1, form.questions.len());
    }
    if asked.asked_by_subagent() {
        title.push_str(" · subagent");
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(fg(theme().permission))
        .title(Span::styled(format!(" {title} "), bold))
        .title(Line::styled(" esc ", dim).right_aligned());
    let inner = block.inner(rect);
    Clear.render(rect, f.buffer_mut());
    block.render(rect, f.buffer_mut());
    if inner.height < 3 || inner.width < 8 {
        return;
    }
    let body = Rect::new(inner.x + 1, inner.y, inner.width - 2, inner.height);
    let mut lines: Vec<Line> = question
        .into_iter()
        .map(|l| Line::styled(l, bold))
        .collect();
    lines.push(Line::raw(""));
    let first_row = lines.len();
    let row_width = body.width as usize;
    let mut cursor = None;
    for i in 0..rows {
        let selected = form.selected == i;
        let pointer = if selected { "› " } else { "  " };
        let mark = match (q.multiple, i < q.options.len()) {
            (true, true) if form.chosen.get(i) == Some(&true) => "[x] ",
            (true, true) => "[ ] ",
            _ => "",
        };
        let number = format!("{}. ", i + 1);
        let lead = format!("{pointer}{mark}{number}");
        let label_style = if selected { bold } else { Style::default() };
        let line = match q.options.get(i) {
            Some(o) => {
                let mut spans = vec![
                    Span::styled(lead, fg(theme().accent)),
                    Span::styled(o.label.clone(), label_style),
                ];
                if let Some(d) = &o.description {
                    spans.push(Span::styled(format!("  {d}"), dim));
                }
                cut_line(spans, row_width)
            }
            None if form.typing || !form.text.is_empty() => {
                let room = row_width.saturating_sub(lead.chars().count() + 1);
                // The end of what is typed, when it is longer than the row.
                let skip = form.text.chars().count().saturating_sub(room);
                let shown: String = form.text.chars().skip(skip).collect();
                if form.typing {
                    cursor = Some((lead.chars().count() + shown.chars().count()) as u16);
                }
                Line::from(vec![
                    Span::styled(lead, fg(theme().accent)),
                    Span::raw(shown),
                ])
            }
            None => Line::from(vec![
                Span::styled(lead, fg(theme().accent)),
                Span::styled("Type your own answer…", dim),
            ]),
        };
        lines.push(line);
    }
    let selected_row = body.y + (first_row + form.selected) as u16;
    if selected_row < body.y + body.height {
        f.buffer_mut().set_style(
            Rect::new(inner.x, selected_row, inner.width, 1),
            Style::default().bg(theme().user),
        );
    }
    Paragraph::new(lines).render(body, f.buffer_mut());
    let hints = Rect::new(body.x, inner.y + inner.height - 1, body.width, 1);
    Paragraph::new(Line::styled(cut(&form.hints(), row_width), dim)).render(hints, f.buffer_mut());
    if let Some(col) = cursor {
        if selected_row < body.y + body.height {
            f.set_cursor_position(Position::new(
                body.x + col.min(body.width.saturating_sub(1)),
                selected_row,
            ));
        }
    }
}

fn draw_key_field(f: &mut Frame, inner: Rect, s: &crate::picker::Screen) {
    let dim = fg(theme().dim);
    let field = Rect::new(inner.x + 1, inner.y, inner.width - 2, 1);
    let typed = s.secret.chars().count();
    let label = "API key  ";
    let count = if typed > 0 {
        format!("  {typed} characters")
    } else {
        String::new()
    };
    let room = (field.width as usize).saturating_sub(label.len() + count.len() + 1);
    let dots = "•".repeat(typed.min(room));
    let mut spans = vec![Span::styled(label, dim)];
    if typed == 0 {
        spans.push(Span::styled("paste or type it here", dim));
    } else {
        spans.push(Span::raw(dots.clone()));
        spans.push(Span::styled(count, dim));
    }
    Paragraph::new(Line::from(spans)).render(field, f.buffer_mut());
    if !s.loading {
        let at = (label.len() + dots.chars().count()) as u16;
        f.set_cursor_position(Position::new(
            field.x + at.min(field.width.saturating_sub(1)),
            field.y,
        ));
    }
    for (n, line) in s.prompt.iter().enumerate() {
        let y = inner.y + 2 + n as u16;
        if y >= inner.y + inner.height - 1 {
            break;
        }
        let row = Rect::new(inner.x + 1, y, inner.width - 2, 1);
        Paragraph::new(Line::styled(cut(line, row.width as usize), dim))
            .render(row, f.buffer_mut());
    }
    let last = Rect::new(inner.x + 1, inner.y + inner.height - 1, inner.width - 2, 1);
    let line = if let Some(note) = &s.note {
        Line::styled(cut(note, last.width as usize), fg(theme().error))
    } else if let Some(info) = &s.info {
        Line::styled(cut(info, last.width as usize), fg(theme().warning))
    } else {
        Line::styled(s.hints(), dim)
    };
    Paragraph::new(line).render(last, f.buffer_mut());
}

/// Context use as tokens and a share of the window. Tokens are shown because a short conversation stays under 1%
/// of a large window for a while, and a bare "0%" reads as if nothing were counted.
pub(crate) fn context_label(used: u64, size: u64) -> String {
    let pct = match (used * 100).checked_div(size) {
        None => return format!("context {}", tokens(used)),
        Some(0) if used > 0 => "<1%".to_string(),
        Some(p) => format!("{p}%"),
    };
    format!("context {}/{} {pct}", tokens(used), tokens(size))
}

/// What the session has cost: cents and below with a third digit, so the first calls of a cheap model do not
/// read as nothing.
pub(crate) fn cost_label(c: &codezal_protocol::Cost) -> String {
    let digits = if c.amount < 1.0 { 3 } else { 2 };
    match c.currency.as_str() {
        "USD" => format!("${:.*}", digits, c.amount),
        other => format!("{:.*} {other}", digits, c.amount),
    }
}

/// Tokens read from the prompt cache and their share of all input: how much of each request was not paid for
/// again in full.
pub(crate) fn cache_label(read: u64, input: u64) -> String {
    match (read * 100).checked_div(input) {
        Some(p) => format!("cache {} {p}%", tokens(read)),
        None => format!("cache {}", tokens(read)),
    }
}

pub(crate) fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=9_999 => format!("{:.1}k", n as f64 / 1000.0),
        10_000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// Writes the home folder as `~`.
pub fn home_relative(path: &str) -> String {
    // Windows has `USERPROFILE` where Unix has `HOME`, and separates folders with `\\` as well.
    let Some(home) = ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|h| h.to_string_lossy().into_owned())
        .find(|h| !h.is_empty())
    else {
        return path.to_string();
    };
    let home = home.trim_end_matches(['/', '\\']);
    if home.is_empty() {
        return path.to_string();
    }
    match path.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Keeps the end of `path` within `width` characters, marking a cut with `…`.
fn fit_path(path: &str, width: usize) -> String {
    let n = path.chars().count();
    if n <= width {
        return path.to_string();
    }
    if width < 2 {
        return String::new();
    }
    let tail: String = path.chars().skip(n - (width - 1)).collect();
    format!("…{tail}")
}

/// The keys under a permission question. The "always" option names what it would allow (`git push *`), which
/// is not always the whole tool, and is left out when the agent offers none.
/// A question to allow a call, in `width` columns and at most `room` rows: the question, what it is about (a
/// command with all of its lines, cut with a note when longer than there is room for), the answers numbered with
/// the chosen one marked, and the keys.
fn permission_lines(p: &crate::app::Permission, width: u16, room: usize) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    let width = width.max(8) as usize;
    let choices = p.choices();
    // The question, a gap, a gap after the subject, the answers, a gap and the keys.
    let fixed = 5 + choices.len();
    let mut lines = vec![
        Line::styled(p.question(), Style::default().add_modifier(Modifier::BOLD)),
        Line::raw(""),
    ];
    let subject: Vec<String> = clean(&p.subject())
        .lines()
        .flat_map(|l| wrap_columns(l, width - 2))
        .collect();
    let shown = room.saturating_sub(fixed).max(1);
    if subject.len() > shown {
        let more = subject.len() - (shown - 1).max(1);
        for l in subject.iter().take((shown - 1).max(1)) {
            lines.push(Line::raw(format!("  {l}")));
        }
        lines.push(Line::styled(format!("  … {more} more lines"), dim));
    } else {
        lines.extend(subject.iter().map(|l| Line::raw(format!("  {l}"))));
    }
    lines.push(Line::raw(""));
    for (i, (label, _)) in choices.iter().enumerate() {
        let line = format!("{}. {label}", i + 1);
        lines.push(if i == p.selected {
            Line::from(vec![
                Span::styled("❯ ", fg(theme().permission)),
                Span::styled(line, fg(theme().permission).add_modifier(Modifier::BOLD)),
            ])
        } else {
            Line::raw(format!("  {line}"))
        });
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        format!("↑↓ choose · Enter answer · 1-{} · Esc no", choices.len()),
        dim,
    ));
    lines
}

/// A line cut into rows of at most `width` columns, at spaces where it can be and inside a word longer than a row,
/// for text whose rows must be counted before it is drawn.
fn wrap_columns(line: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = vec![String::new()];
    for word in line.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        let row = rows.last_mut().expect("rows start with one");
        let used = row.chars().count();
        if used > 0 && used + 1 + word.len() <= width {
            row.push(' ');
        } else if used > 0 {
            rows.push(String::new());
        }
        while word.len() > width {
            let rest = word.split_off(width);
            rows.last_mut()
                .expect("rows start with one")
                .extend(word.iter());
            rows.push(String::new());
            word = rest;
        }
        rows.last_mut()
            .expect("rows start with one")
            .extend(word.iter());
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_input_wraps_long_lines_and_knows_where_the_cursor_is() {
        let rows = |t: &str, c, w| input_rows(t, c, w);
        assert_eq!(rows("", 0, 5), (vec![String::new()], (0, 0)));
        assert_eq!(
            rows("abcdefg", 7, 5),
            (vec!["abcde".into(), "fg".into()], (1, 2))
        );
        assert_eq!(rows("abcdefg", 5, 5).1, (1, 0), "the first of the next row");
        assert_eq!(rows("abcdefg", 2, 5).1, (0, 2));
        // At the end of a full row the cursor starts a row of its own.
        assert_eq!(
            rows("abcde", 5, 5),
            (vec!["abcde".into(), String::new()], (1, 0))
        );
        assert_eq!(
            rows("ab\ncd", 4, 5),
            (vec!["ab".into(), "cd".into()], (1, 1))
        );
        // A wide character that does not fit goes to the next row whole.
        assert_eq!(
            rows("abcd漢", 5, 5).0,
            vec!["abcd".to_string(), "漢".into()]
        );
    }

    fn render_picker(stack: &[crate::picker::Screen]) -> String {
        let backend = ratatui::backend::TestBackend::new(90, 30);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let rows = std::cell::Cell::new(0);
        terminal
            .draw(|f| draw_picker(f, f.area(), stack, &rows))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_key_field_shows_dots_and_never_the_key() {
        use crate::picker::{Kind, Screen};
        let providers = Screen::new(Kind::Providers, "Providers");
        let mut key = Screen::key_field(
            "deepseek",
            "DeepSeek",
            vec!["Paste or type the API key for DeepSeek.".into()],
        );
        key.paste("sk-secret-4242\n");
        let screen = render_picker(&[providers, key]);
        assert!(!screen.contains("secret"), "{screen}");
        assert!(!screen.contains("4242"), "{screen}");
        assert!(screen.contains("••••••••••••••  14 characters"), "{screen}");
        assert!(screen.contains("Providers › DeepSeek key"), "{screen}");
        assert!(screen.contains("Enter check and save"), "{screen}");
    }

    #[test]
    fn the_command_list_sits_above_the_input_with_the_selection_marked() {
        let agent: Vec<crate::slash::AgentCommand> = (0..10)
            .map(|i| crate::slash::AgentCommand::new(&format!("skill:s{i}"), &format!("skill {i}")))
            .collect();
        let items = crate::slash::matches("/", &agent);
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 20));
        let main = Rect::new(0, 0, 60, 16);
        let input = Rect::new(0, 16, 60, 3);
        // The first of the agent's commands, after the built-in ones.
        let first_skill = crate::slash::BUILT_IN.len();
        draw_menu(&mut buf, main, input, &items, first_skill, first_skill - 7);
        let row = |y: u16| -> String {
            (0..60)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
        };
        // Eight rows and a count, ending on the row above the input.
        assert_eq!(row(15), format!("   ({}/{})", first_skill + 1, items.len()));
        assert!(row(14).starts_with(" › /skill:s0"), "{}", row(14));
        let top = format!("   /{}", crate::slash::BUILT_IN[first_skill - 7].0);
        assert!(row(7).starts_with(&top), "{}", row(7));
        assert_eq!(row(6), "");
        // The selected row's colour reaches the panel's right edge.
        assert_eq!(buf[(59, 14)].bg, theme().user);
        assert_eq!(buf[(59, 13)].bg, theme().panel);
    }

    #[test]
    fn a_long_command_and_what_it_takes_are_cut_only_when_the_row_is_narrow() {
        let prompt = crate::slash::AgentCommand::from_announced(&serde_json::json!({
            "name": "mcp:weather:forecast", "description": "the forecast",
            "input": {"hint": "<city> [unit] [days]"},
        }))
        .unwrap();
        let items = crate::slash::matches("/mcp:weather", &[prompt]);
        let row = |width: u16| -> String {
            let mut buf = Buffer::empty(Rect::new(0, 0, width, 6));
            let main = Rect::new(0, 0, width, 3);
            let input = Rect::new(0, 3, width, 3);
            draw_menu(&mut buf, main, input, &items, 0, 0);
            (0..width)
                .map(|x| buf[(x, 2)].symbol().to_string())
                .collect::<String>()
        };
        let label = "/mcp:weather:forecast <city> [unit] [days]";
        assert!(
            row(120).contains(&format!("{label}  the forecast")),
            "{}",
            row(120)
        );
        assert!(
            row(60).contains("/mcp:weather:forecast <city> [u…  the forecast"),
            "{}",
            row(60)
        );
    }

    #[test]
    fn a_question_is_wrapped_between_words_and_a_long_word_is_cut() {
        assert_eq!(
            wrap_words("Which database should it use?", 12),
            ["Which", "database", "should it", "use?"]
        );
        assert_eq!(wrap_words("abcdefghij x", 4), ["abcd", "efgh", "ij x"]);
        assert_eq!(wrap_words("", 10), [""]);
    }

    #[test]
    fn a_question_to_allow_shows_the_command_whole_and_numbered_answers() {
        use crate::app::permission::tests::asking;
        use codezal_protocol::PermissionOption;
        let option = |id: &str, kind: &str| PermissionOption {
            option_id: id.into(),
            name: id.into(),
            kind: kind.into(),
        };
        let command = "cd /a/long/folder && python3 -I tests/run.py --flag\necho done";
        let mut p = asking(
            ToolKind::Execute,
            "cd /a/long/folder",
            serde_json::json!({ "command": command }),
            vec![
                option("allow", "allow_once"),
                option("reject", "reject_once"),
            ],
        );
        let lines = texts(&permission_lines(&p, 30, 20));
        assert_eq!(
            lines,
            [
                "Run this command?",
                "",
                "  cd /a/long/folder && python3",
                "  -I tests/run.py --flag",
                "  echo done",
                "",
                "❯ 1. Yes",
                "  2. No",
                "",
                "↑↓ choose · Enter answer · 1-2 · Esc no",
            ]
        );
        // Moved to "No".
        p.selected = 1;
        let lines = texts(&permission_lines(&p, 30, 20));
        assert_eq!(lines[6..8], ["  1. Yes", "❯ 2. No"]);
        // With little room, the command is cut and says how much is left out.
        let lines = texts(&permission_lines(&p, 30, 9));
        assert_eq!(
            lines[2..4],
            ["  cd /a/long/folder && python3", "  … 2 more lines"]
        );
        assert_eq!(lines.len(), 9);
    }

    #[test]
    fn a_selection_takes_the_text_in_reading_order() {
        let mut buf = Buffer::with_lines(["one two   ", "three     ", "four five "]);
        let area = buf.area;
        // From "two" on the first row to "four" on the last, dragged backwards.
        let text = select(&mut buf, area, Position::new(3, 2), Position::new(4, 0));
        assert_eq!(text, "two\nthree\nfour");
        assert!(buf[(4, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(3, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(4, 2)].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn a_wide_character_is_taken_once() {
        let mut buf = Buffer::with_lines(["a界b  "]);
        let area = buf.area;
        assert_eq!(
            select(&mut buf, area, Position::new(0, 0), Position::new(5, 0)),
            "a界b"
        );
    }

    #[test]
    fn a_long_help_row_is_cut_at_the_edge_not_wrapped() {
        let text = "keys\n  Enter  send\n  /skill:pdf  Use this skill whenever the user wants to do anything";
        let lines: Vec<String> = help_lines(text, 30).iter().map(|l| l.to_string()).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], "  Enter  send");
        assert_eq!(lines[2].chars().count(), 30);
        assert!(lines[2].ends_with('…'));
    }

    #[test]
    fn a_git_diff_is_coloured_by_its_lines_and_says_what_it_left_out() {
        let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n same\tx";
        let mut shown = crate::gitdiff::shown(text, &["y".into()], false);
        shown.more = 3;
        let lines = git_diff_lines(&shown);
        let p = theme();
        let colour = |i: usize| lines[i].style.fg;
        assert_eq!(colour(0), Some(p.accent));
        assert_eq!(colour(1), Some(p.dim));
        assert_eq!(colour(3), Some(p.dim));
        assert_eq!(colour(4), Some(p.removed));
        assert_eq!(colour(5), Some(p.added));
        assert_eq!(colour(6), None);
        // Tabs become spaces, as everywhere in the transcript.
        assert_eq!(lines[6].to_string(), " same   x");
        assert_eq!(lines[7].to_string(), "untracked files");
        assert_eq!(colour(8), Some(p.added));
        assert_eq!(
            lines.last().unwrap().to_string(),
            "… 3 more lines; run git diff to see all"
        );
    }

    #[test]
    fn the_banner_writes_the_word_then_the_help() {
        let text = |w| -> Vec<String> {
            banner_lines(w, None)
                .iter()
                .map(|l| l.to_string())
                .collect()
        };
        let wide = text(200);
        assert_eq!(wide.len(), WORDMARK.len() + 2);
        for (line, row) in wide.iter().zip(WORDMARK) {
            assert!(line.trim_start().starts_with(row.trim_start()), "{line}");
        }
        assert!(wide[3].ends_with(env!("CARGO_PKG_VERSION")));
        assert_eq!(wide[4], "");
        assert_eq!(
            wide[5].trim_start(),
            crate::app::start_line(crate::keys::current())
        );
        // In the middle: as much room on the left as on the right, to a column. The word's last row is its widest,
        // with the version; the rows start at one column, so the word stays whole.
        let left = |l: &str| l.len() - l.trim_start().len();
        let right = |l: &str| 200 - l.chars().count();
        for l in [&wide[3], &wide[5]] {
            assert!(left(l).abs_diff(right(l)) <= 1, "{l}");
        }
        assert!(wide[1..4].iter().all(|l| left(l) == left(&wide[3])));
        // The start line fits an 80-column terminal whole.
        assert!(
            crate::app::start_line(crate::keys::current())
                .chars()
                .count()
                <= 80
        );
        // Every row of the word is as wide, so the version lines up at its foot.
        assert!(WORDMARK
            .iter()
            .all(|r| r.chars().count() == WORDMARK[0].chars().count()));
        // Too narrow for the word: plain text, and help cut rather than wrapped.
        let narrow = text(30);
        assert_eq!(
            narrow[0].trim_start(),
            format!("codezal {}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(narrow.len(), 3);
        assert!(narrow.iter().all(|l| l.chars().count() <= 30), "{narrow:?}");
        assert!(narrow[2].ends_with('…'));
    }

    #[test]
    fn a_newer_release_is_told_under_the_help() {
        let lines: Vec<String> = banner_lines(200, Some("9.0.0"))
            .iter()
            .map(|l| l.to_string())
            .collect();
        assert_eq!(lines.len(), WORDMARK.len() + 3);
        assert_eq!(
            lines.last().unwrap().trim(),
            "codezal 9.0.0 is out: quit and run `codezal update`"
        );
    }

    #[test]
    fn scrolling_stops_at_the_top_and_keeps_its_place() {
        // 100 rows on a 20-row screen: at most 80 up, however far the wheel went.
        assert_eq!(settle_scroll(500, 100, 100, 20), 80);
        assert_eq!(settle_scroll(usize::MAX, 100, 100, 20), 80);
        // Following the end, new rows keep it at the end.
        assert_eq!(settle_scroll(0, 100, 130, 20), 0);
        // Reading higher up, 30 new rows move the offset with them.
        assert_eq!(settle_scroll(10, 100, 130, 20), 40);
        // Fewer rows than the screen: nothing to scroll.
        assert_eq!(settle_scroll(5, 0, 10, 20), 0);
        // The last turn's work folded into 80 fewer rows below what is read: it stays on screen.
        assert_eq!(settle_scroll(100, 200, 120, 40), 20);
        // More rows gone than the offset: the end of the transcript.
        assert_eq!(settle_scroll(10, 200, 120, 40), 0);
    }

    #[test]
    fn only_the_rows_on_screen_are_drawn() {
        // Entries of 3, 4 and 5 rows; a screen of 6 rows.
        let rows = [3, 4, 5];
        assert_eq!(window(&rows, 6, 0), (1, 3));
        assert_eq!(window(&rows, 6, 2), (1, 1));
        assert_eq!(window(&rows, 6, 5), (0, 1));
        assert_eq!(window(&rows, 6, 100), (0, 0));
        assert_eq!(window(&rows, 20, 0), (0, 0));
        assert_eq!(window(&[], 6, 0), (0, 0));
    }

    #[test]
    fn answers_start_in_the_column_of_your_message_text() {
        let entries = vec![Entry::User("hi".into()), Entry::Agent("hello".into())];
        let mut cache = DrawCache::default();
        let rows = cache.update(&entries, 20, false, &HashSet::new(), None, &HashMap::new());
        let area = Rect::new(0, 0, 20, rows.iter().sum::<usize>() as u16);
        let mut buf = Buffer::empty(area);
        draw_transcript(&mut buf, area, &cache.drawn, 0, 0);
        let row = |y: u16| -> String { (0..20).map(|x| buf[(x, y)].symbol()).collect() };
        // The message: padding row, its text, padding row, gap; then the answer.
        assert!(row(1).starts_with(" hi "), "{:?}", row(1));
        assert!(row(4).starts_with(" hello"), "{:?}", row(4));
    }

    #[test]
    fn an_entry_is_drawn_again_only_when_it_changes() {
        let mut cache = DrawCache::default();
        let mut entries = vec![Entry::Info("a".into()), Entry::Agent("one".into())];
        // One content row and a gap each.
        assert_eq!(
            cache.update(&entries, 40, false, &HashSet::new(), None, &HashMap::new()),
            [2, 2]
        );
        let first = cache.drawn[0].lines.as_ptr();
        entries[1] = Entry::Agent("one\n\ntwo".into());
        assert_eq!(
            cache.update(&entries, 40, false, &HashSet::new(), None, &HashMap::new()),
            [2, 4]
        );
        assert_eq!(cache.drawn[0].lines.as_ptr(), first);
        // "one" and "two" wrap in the 2 columns left inside the inset.
        let narrow = 2 + 2 * INSET;
        assert_eq!(
            cache.update(
                &entries,
                narrow,
                false,
                &HashSet::new(),
                None,
                &HashMap::new()
            ),
            [2, 6]
        );
        entries.pop();
        assert_eq!(
            cache.update(
                &entries,
                narrow,
                false,
                &HashSet::new(),
                None,
                &HashMap::new()
            ),
            [2]
        );
    }

    #[test]
    fn panels_add_padding_and_wrap_inside_it() {
        let mut cache = DrawCache::default();
        // A padding row above and below, a gap, and the text wrapped to width - 2.
        let entries = vec![Entry::User("abcdef".into())];
        assert_eq!(
            cache.update(&entries, 8, false, &HashSet::new(), None, &HashMap::new()),
            [4]
        );
        assert_eq!(
            cache.update(&entries, 5, false, &HashSet::new(), None, &HashMap::new()),
            [5]
        );
    }

    fn tool(kind: ToolKind, title: &str, output: &str, status: ToolCallStatus) -> Entry {
        Entry::Tool {
            id: "t".into(),
            title: title.into(),
            kind: Some(kind),
            detail: String::new(),
            status,
            output: output.into(),
            took: Some(std::time::Duration::from_millis(1234)),
            children: Vec::new(),
            subagent: false,
            sub_session: None,
            started: None,
            looks: false,
            diff: None,
        }
    }

    fn subagent(id: &str, calls: usize, status: ToolCallStatus) -> Entry {
        let mut children: Vec<_> = (1..=calls)
            .map(|i| crate::app::SubCall {
                id: format!("{id}/{i}"),
                title: format!("Read f{i}"),
                status: ToolCallStatus::Completed,
            })
            .collect();
        let running = matches!(status, ToolCallStatus::InProgress);
        if let (true, Some(last)) = (running, children.last_mut()) {
            last.status = ToolCallStatus::InProgress;
        }
        Entry::Tool {
            id: id.into(),
            title: format!("explore · find {id}"),
            kind: Some(ToolKind::Other),
            detail: String::new(),
            status,
            output: "the answer\nin lines".into(),
            took: (!running).then(|| std::time::Duration::from_millis(12_300)),
            children,
            subagent: true,
            sub_session: Some(format!("kid-{id}")),
            started: None,
            looks: false,
            diff: None,
        }
    }

    #[test]
    fn subagents_called_together_are_one_list_of_one_row_each() {
        let entries = vec![
            subagent("a", 2, ToolCallStatus::InProgress),
            subagent("b", 3, ToolCallStatus::Completed),
            Entry::Agent("done".into()),
        ];
        let mut cache = DrawCache::default();
        // The heading and the first row; the last row and the gap after the list; the answer and its gap.
        assert_eq!(
            cache.update(&entries, 60, false, &HashSet::new(), None, &HashMap::new()),
            [2, 2, 2]
        );
        let a = texts(&cache.drawn[0].lines);
        assert_eq!(a[0], "2 subagents · 1 working · click one to see its work");
        assert!(a[1].starts_with("  ├ ◐ explore find a"), "{}", a[1]);
        assert!(a[1].ends_with("2 calls · Read f2"), "{}", a[1]);
        assert_eq!(a[1].chars().count(), usize::from(60 - 2 * INSET));
        let b = texts(&cache.drawn[1].lines);
        assert!(b[0].starts_with("  └ ✓ explore find b"), "{}", b[0]);
        assert!(b[0].ends_with("3 calls · 12.3s"), "{}", b[0]);
        // The answer the subagent gave is in its own view, not under its row.
        assert!(!b.iter().any(|l| l.contains("the answer")));

        // A third subagent joins the list: the row that was last no longer ends it.
        let mut more = entries.clone();
        more.insert(2, subagent("c", 0, ToolCallStatus::InProgress));
        assert_eq!(
            cache.update(&more, 60, false, &HashSet::new(), None, &HashMap::new()),
            [2, 1, 2, 2]
        );
        assert!(texts(&cache.drawn[1].lines)[0].starts_with("  ├ ✓"));
        assert!(texts(&cache.drawn[2].lines)[0].ends_with("starting"));

        // A subagent waiting for a free place says so; a working one counts its time.
        let mut waits = subagent("w", 0, ToolCallStatus::Pending);
        let mut works = subagent("r", 2, ToolCallStatus::InProgress);
        if let Entry::Tool { started, took, .. } = &mut works {
            *started = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(65));
            *took = None;
        }
        if let Entry::Tool { took, .. } = &mut waits {
            *took = None;
        }
        let mut c = DrawCache::default();
        c.update(
            &[works, waits],
            70,
            false,
            &HashSet::new(),
            None,
            &HashMap::new(),
        );
        let head = texts(&c.drawn[0].lines);
        assert_eq!(
            head[0],
            "2 subagents · 1 working · 1 waiting · click one to see its work"
        );
        assert!(
            head[1].ends_with("2 calls · 1m 05s · Read f2"),
            "{}",
            head[1]
        );
        let w = texts(&c.drawn[1].lines);
        assert!(w[0].starts_with("  └ ◌ explore find w"), "{}", w[0]);
        assert!(w[0].ends_with(" waiting"), "{}", w[0]);
        assert_eq!(clock(59), "59s");
        assert_eq!(clock(3600 + 5), "60m 05s");

        // A narrow screen cuts the rows rather than wrapping them.
        for width in [24, 12] {
            assert_eq!(
                cache.update(
                    &entries,
                    width,
                    false,
                    &HashSet::new(),
                    None,
                    &HashMap::new()
                ),
                [2, 2, 2]
            );
            for d in &cache.drawn[..2] {
                for l in texts(&d.lines) {
                    assert!(l.chars().count() <= width as usize, "{l:?} at {width}");
                }
            }
        }

        // Ctrl+O lists each one's calls under its row.
        let rows = cache.update(&entries, 60, true, &HashSet::new(), None, &HashMap::new());
        assert_eq!(rows, [4, 5, 2]);
        assert_eq!(texts(&cache.drawn[0].lines)[2], "  │     ⎿ ✓ Read f1");
    }

    #[test]
    fn a_click_on_a_subagents_row_names_its_call_and_nothing_else_does() {
        let entries = vec![
            Entry::Agent("look".into()),
            subagent("a", 1, ToolCallStatus::Completed),
            subagent("b", 1, ToolCallStatus::Completed),
        ];
        let mut cache = DrawCache::default();
        let rows = cache.update(&entries, 40, false, &HashSet::new(), None, &HashMap::new());
        assert_eq!(rows, [2, 2, 2]);
        let a = Some(Target::Subagent("a".into()));
        let b = Some(Target::Subagent("b".into()));
        // The text and its gap, the heading, the two rows, the gap after the list, and the screen below it.
        assert_eq!(
            cache.targets(0, 0, 7),
            [None, None, None, a.clone(), b.clone(), None, None]
        );
        // Scrolled so the screen starts at the first subagent's row.
        assert_eq!(cache.targets(1, 1, 2), [a, b]);
    }

    fn texts(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn an_edit_shows_the_lines_it_changes_instead_of_its_output() {
        let mut e = tool(
            ToolKind::Edit,
            "Edit src/a.rs",
            "Edited src/a.rs (1 replacement).",
            ToolCallStatus::Completed,
        );
        if let Entry::Tool { diff, .. } = &mut e {
            *diff = Some(crate::diff::Change::new(Some("a\nb\nc\n"), "a\nB\nc\n"));
        }
        assert_eq!(
            texts(&tool_lines(&e, false)),
            [
                "• Edit src/a.rs · +1 -1 · 1.2s",
                "  └ 1   a",
                "    2 - b",
                "    2 + B",
                "    3   c"
            ]
        );
        // A long change shows its start until Ctrl+O shows all of it.
        let new: Vec<String> = (1..=30).map(|i| format!("l{i}")).collect();
        if let Entry::Tool { diff, .. } = &mut e {
            *diff = Some(crate::diff::Change::new(None, &new.join("\n")));
        }
        let shown = texts(&tool_lines(&e, false));
        assert_eq!(shown.len(), 1 + DIFF_PREVIEW_LINES + 1);
        assert_eq!(shown.last().unwrap(), "    … 18 more lines");
        assert_eq!(tool_lines(&e, true).len(), 1 + 30);
        // A failed edit changed nothing: its error is shown.
        if let Entry::Tool { status, output, .. } = &mut e {
            *status = ToolCallStatus::Failed;
            *output = "Could not find the text".into();
        }
        assert_eq!(
            texts(&tool_lines(&e, false))[1],
            "  └ Could not find the text"
        );
    }

    #[test]
    fn a_command_is_one_line_with_the_end_of_its_output_under_it() {
        let out: Vec<String> = (1..=15).map(|i| format!("line {i}")).collect();
        let e = tool(
            ToolKind::Execute,
            "ls",
            &out.join("\n"),
            ToolCallStatus::Completed,
        );
        assert_eq!(
            texts(&tool_lines(&e, false)),
            [
                "• $ ls · 1.2s",
                "  └ … 12 earlier lines",
                "    line 13",
                "    line 14",
                "    line 15"
            ]
        );
        assert_eq!(tool_lines(&e, true).len(), 1 + 15);
        // A short output is shown whole, a command with none is its title alone.
        let short = tool(ToolKind::Execute, "ls", "a\nb", ToolCallStatus::Completed);
        assert_eq!(
            texts(&tool_lines(&short, false)),
            ["• $ ls · 1.2s", "  └ a", "    b"]
        );
        let quiet = tool(ToolKind::Execute, "true", "", ToolCallStatus::Completed);
        assert_eq!(texts(&tool_lines(&quiet, false)), ["• $ true · 1.2s"]);
        // Other output shows its start.
        let other = tool(
            ToolKind::Other,
            "Ask docs",
            &out.join("\n"),
            ToolCallStatus::Completed,
        );
        let shown = texts(&tool_lines(&other, false));
        assert_eq!(shown[1], "  └ line 1");
        assert_eq!(shown[4], "    … 12 more lines");
        // Nothing of it sits on a panel.
        let mut cache = DrawCache::default();
        assert_eq!(
            cache.update(&[e], 40, false, &HashSet::new(), None, &HashMap::new()),
            [6]
        );
        assert_eq!(cache.drawn[0].panel, None);
    }

    #[test]
    fn reading_searching_and_fetching_count_what_they_got() {
        let e = tool(
            ToolKind::Read,
            "Read src/a.rs",
            "fn a() {}\nfn b() {}",
            ToolCallStatus::Completed,
        );
        assert_eq!(
            texts(&tool_lines(&e, false)),
            ["• Read src/a.rs · 2 lines · 1.2s"]
        );
        assert!(texts(&tool_lines(&e, true)).contains(&"    fn b() {}".to_string()));
        let fetch = tool(
            ToolKind::Fetch,
            "Fetch https://example.com",
            "x",
            ToolCallStatus::Completed,
        );
        assert_eq!(
            texts(&tool_lines(&fetch, false)),
            ["• Fetch https://example.com · 1 line · 1.2s"]
        );
        // A failure shows why, at the end of what it said.
        let failed = tool(
            ToolKind::Read,
            "Read x",
            "no such file",
            ToolCallStatus::Failed,
        );
        assert_eq!(
            texts(&tool_lines(&failed, false)),
            ["✗ Read x · 1.2s", "  └ no such file"]
        );
    }

    #[test]
    fn looking_calls_in_a_row_are_one_line_until_clicked() {
        use crate::groups::tests::{call, read};
        let mut entries = vec![
            Entry::Agent("look".into()),
            read("a"),
            Entry::Thought("then the tests".into()),
            call(
                "b",
                ToolKind::Search,
                "Grep fn main",
                ToolCallStatus::InProgress,
            ),
        ];
        let mut cache = DrawCache::default();
        let none = HashSet::new();
        // While one runs, it shows under the line.
        assert_eq!(
            cache.update(&entries, 60, false, &none, None, &HashMap::new()),
            [2, 3]
        );
        assert_eq!(
            texts(&cache.drawn[1].lines),
            [
                "◐ Exploring 1 file, 1 search",
                "  └ ◐ Grep fn main · 1 line · 500ms"
            ]
        );
        // Done: one line, which a click opens and closes.
        if let Entry::Tool { status, .. } = &mut entries[3] {
            *status = ToolCallStatus::Completed;
        }
        assert_eq!(
            cache.update(&entries, 60, false, &none, None, &HashMap::new()),
            [2, 2]
        );
        assert_eq!(
            texts(&cache.drawn[1].lines),
            ["▸ Explored 1 file, 1 search · 1.0s"]
        );
        let key = Target::Toggle("explored:a".into());
        assert_eq!(
            cache.targets(0, 0, 5),
            [None, None, Some(key.clone()), None, None]
        );
        let open = HashSet::from(["explored:a".to_string()]);
        assert_eq!(
            cache.update(&entries, 60, false, &open, None, &HashMap::new()),
            [2, 5]
        );
        assert_eq!(
            texts(&cache.drawn[1].lines),
            [
                "▾ Explored 1 file, 1 search · 1.0s",
                "  └ Read a.rs · 1 line · 500ms",
                "    then the tests",
                "    Grep fn main · 1 line · 500ms"
            ]
        );
        assert_eq!(cache.row_of("explored:a"), Some(2));
        // Ctrl+O shows each call on its own, with its output.
        assert_eq!(
            cache
                .update(&entries, 60, true, &none, None, &HashMap::new())
                .len(),
            4
        );
    }

    #[test]
    fn a_finished_turn_is_one_line_a_click_opens() {
        let entries = crate::groups::tests::turn();
        let mut cache = DrawCache::default();
        let none = HashSet::new();
        // Running, every step shows.
        assert_eq!(
            cache
                .update(&entries, 80, false, &none, Some(true), &HashMap::new())
                .len(),
            9
        );
        // Ended: the message, the steps' line, the failed call and the error, the answer.
        let rows = cache.update(&entries, 80, false, &none, Some(false), &HashMap::new());
        assert_eq!(rows, [4, 2, 3, 2, 2]);
        assert_eq!(
            texts(&cache.drawn[1].lines),
            ["▸ 7 steps · 1 edit, 2 commands, 2 reads, 1 message, 1 thought"]
        );
        assert!(texts(&cache.drawn[2].lines)[0].starts_with("✗ $ cargo test"));
        let key = Some(Target::Toggle("steps:a".into()));
        assert_eq!(cache.targets(0, 0, 6), [None, None, None, None, key, None]);
        // Opened: the line, then each step, the reads together.
        let open = HashSet::from(["steps:a".to_string()]);
        let rows = cache.update(&entries, 80, false, &open, Some(false), &HashMap::new());
        assert_eq!(rows.len(), 10);
        assert!(texts(&cache.drawn[1].lines)[0].starts_with("▾ 7 steps"));
        assert!(texts(&cache.drawn[3].lines)[0].starts_with("▸ Explored 2 files"));
        // Run in this TUI, the turn's time follows, kept by its message's place.
        let took = HashMap::from([(0, Duration::from_secs(72))]);
        cache.update(&entries, 80, false, &none, Some(false), &took);
        assert_eq!(
            texts(&cache.drawn[1].lines),
            ["▸ 7 steps · 1 edit, 2 commands, 2 reads, 1 message, 1 thought · 1m 12s"]
        );
    }

    #[test]
    fn a_turns_time_is_whole_seconds_minutes_and_hours() {
        assert_eq!(turn_label(Duration::from_millis(45_900)), "45s");
        assert_eq!(turn_label(Duration::from_secs(192)), "3m 12s");
        assert_eq!(turn_label(Duration::from_secs(3900)), "1h 5m");
    }

    #[test]
    fn a_group_clicked_open_keeps_its_first_row_where_it_was() {
        // 100 rows on a 20-row screen; the group starts at row 70 and was clicked on screen row 5.
        assert_eq!(hold(100, 70, 5, 20), 15);
        // It grew by 30 rows below it: the offset grows with them.
        assert_eq!(hold(130, 70, 5, 20), 45);
        // Near the top, it cannot be pushed below where the transcript starts.
        assert_eq!(hold(100, 2, 10, 20), 80);
        // Shorter than the screen: nothing to scroll.
        assert_eq!(hold(10, 3, 3, 20), 0);
    }

    #[test]
    fn cache_use_shows_its_share_of_input() {
        assert_eq!(cache_label(64_000, 81_000), "cache 64k 79%");
        assert_eq!(cache_label(0, 5_000), "cache 0 0%");
        assert_eq!(cache_label(10, 0), "cache 10");
    }

    #[test]
    fn the_cost_shows_cents_and_below() {
        let usd = |amount| codezal_protocol::Cost {
            amount,
            currency: "USD".into(),
        };
        assert_eq!(cost_label(&usd(0.0042)), "$0.004");
        assert_eq!(cost_label(&usd(12.345)), "$12.35");
        let eur = codezal_protocol::Cost {
            amount: 2.0,
            currency: "EUR".into(),
        };
        assert_eq!(cost_label(&eur), "2.00 EUR");
    }

    #[test]
    fn small_use_is_not_shown_as_zero() {
        assert_eq!(context_label(1_600, 200_000), "context 1.6k/200k <1%");
        assert_eq!(context_label(0, 200_000), "context 0/200k 0%");
        assert_eq!(context_label(50_000, 200_000), "context 50k/200k 25%");
        assert_eq!(
            context_label(1_200_000, 1_000_000),
            "context 1.2M/1.0M 120%"
        );
        assert_eq!(context_label(5, 0), "context 5");
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(fit_path("~/Documents/codezal", 30), "~/Documents/codezal");
        assert_eq!(fit_path("~/Documents/codezal", 8), "…codezal");
        assert_eq!(fit_path("~/Documents/codezal", 1), "");
        assert_eq!(fit_path("ğüşiöç/çalışma", 8), "…çalışma");
    }

    #[test]
    fn home_is_written_as_tilde() {
        let home = ["HOME", "USERPROFILE"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .find(|h| !h.is_empty())
            .unwrap();
        assert_eq!(home_relative(&format!("{home}/x/y")), "~/x/y");
        assert_eq!(home_relative(&home), "~");
        assert_eq!(
            home_relative(&format!("{home}other")),
            format!("{home}other")
        );
        assert_eq!(home_relative("/opt/x"), "/opt/x");
    }

    #[test]
    fn a_thought_is_named_by_a_sentence_that_is_not_cut_early() {
        let t = "I'm reading README.md first. Then view.rs at 0.5 speed!\n\nAfter that the tests";
        assert_eq!(
            headline(t, true).as_deref(),
            Some("I'm reading README.md first.")
        );
        // Being written, the latest sentence followed by more text; the unfinished tail waits.
        assert_eq!(
            headline(t, false).as_deref(),
            Some("Then view.rs at 0.5 speed!")
        );
        assert_eq!(headline("no sentence ends yet.", false), None);
        assert_eq!(
            headline("no sentence ends", true).as_deref(),
            Some("no sentence ends")
        );
        // A heading set in bold names it, the first once written and the latest while written.
        let bold = "**Reading the tests**\n\nSome words.\n\n**Fixing the bug**\n\nMore.";
        assert_eq!(headline(bold, true).as_deref(), Some("Reading the tests"));
        assert_eq!(headline(bold, false).as_deref(), Some("Fixing the bug"));
        assert_eq!(headline("", true), None);
    }

    #[test]
    fn a_thought_keeps_to_one_row_while_it_streams_and_after() {
        let none = HashSet::new();
        let mut cache = DrawCache {
            live: true,
            ..Default::default()
        };
        let mut entries = vec![Entry::User("go".into()), Entry::Thought("Looking".into())];
        let draw = |cache: &mut DrawCache, entries: &[Entry]| {
            let rows = cache.update(entries, 40, false, &none, None, &HashMap::new());
            (rows[1], texts(&cache.drawn[1].lines))
        };
        assert_eq!(
            draw(&mut cache, &entries),
            (2, vec!["◐ Thinking…".to_string()])
        );
        entries[1] = Entry::Thought(
            "Looking at the code that draws the transcript. It is long and wraps.\n\nMore".into(),
        );
        let (rows, lines) = draw(&mut cache, &entries);
        assert_eq!(rows, 2, "one row and the gap, however long the thought");
        assert_eq!(lines, ["◐ Thinking: It is long and wraps."]);
        // Done, with nothing after it: the same one row, named by its first sentence and cut to the width.
        cache.live = false;
        let (rows, lines) = draw(&mut cache, &entries);
        assert_eq!(rows, 2);
        assert_eq!(lines, ["▸ Thought: Looking at the code that d…"]);
        assert_eq!(
            cache.targets(1, 0, 1)[0],
            Some(Target::Toggle("thought:@1".into()))
        );
    }

    #[test]
    fn a_thought_that_ends_before_a_sentence_does_not_stay_thinking() {
        let none = HashSet::new();
        let mut cache = DrawCache {
            live: true,
            ..Default::default()
        };
        let mut entries = vec![Entry::User("go".into()), Entry::Thought("Looking".into())];
        cache.update(&entries, 40, false, &none, None, &HashMap::new());
        assert_eq!(texts(&cache.drawn[1].lines), ["◐ Thinking…"]);
        // A call comes after it: the thought is done, though its text and its (missing) heading are the same.
        entries.push(Entry::Agent("Done".into()));
        cache.update(&entries, 40, false, &none, None, &HashMap::new());
        assert_eq!(texts(&cache.drawn[1].lines), ["▸ Thought: Looking"]);
    }

    #[test]
    fn a_click_or_ctrl_t_shows_a_thought_whole() {
        let entries = vec![
            Entry::User("go".into()),
            Entry::Thought("First.\nSecond line.".into()),
        ];
        let mut cache = DrawCache::default();
        let none = HashSet::new();
        let clicked = HashSet::from(["thought:@1".to_string()]);
        let draw = |cache: &mut DrawCache, open: &HashSet<String>, flat: bool| {
            cache.update(&entries, 40, flat, open, None, &HashMap::new());
            texts(&cache.drawn[1].lines)
        };
        assert_eq!(draw(&mut cache, &none, false), ["▸ Thought: First."]);
        assert_eq!(
            draw(&mut cache, &clicked, false),
            ["First.", "Second line."]
        );
        // Ctrl+T shows them all whole, and a click then puts one back on its line.
        cache.thoughts = true;
        assert_eq!(draw(&mut cache, &none, false), ["First.", "Second line."]);
        assert_eq!(draw(&mut cache, &clicked, false), ["▸ Thought: First."]);
        // Ctrl+O shows everything whole.
        cache.thoughts = false;
        assert_eq!(draw(&mut cache, &none, true), ["First.", "Second line."]);
    }

    #[test]
    fn the_line_over_the_input_says_what_the_turn_does() {
        use crate::groups::tests::call;
        let mut entries = vec![
            Entry::User("old".into()),
            call("a", ToolKind::Read, "Read a.rs", ToolCallStatus::InProgress),
            Entry::User("go".into()),
        ];
        // An earlier turn's call does not count.
        assert_eq!(doing(&entries, false), "Working");
        entries.push(Entry::Thought("hm".into()));
        assert_eq!(doing(&entries, false), "Thinking");
        entries.push(Entry::Agent("so".into()));
        assert_eq!(doing(&entries, false), "Writing");
        entries.push(call(
            "b",
            ToolKind::Execute,
            "cargo test\n--quiet",
            ToolCallStatus::InProgress,
        ));
        assert_eq!(doing(&entries, false), "Running cargo test");
        entries.push(Entry::Thought("while it runs".into()));
        assert_eq!(doing(&entries, false), "Running cargo test");
        entries[5] = call("c", ToolKind::Read, "Read b.rs", ToolCallStatus::Pending);
        assert_eq!(doing(&entries, false), "Read b.rs");
        assert_eq!(doing(&entries, true), "Waiting for your answer");
        let mut sub = call("s", ToolKind::Other, "explore", ToolCallStatus::InProgress);
        if let Entry::Tool { subagent, .. } = &mut sub {
            *subagent = true;
        }
        let entries = vec![Entry::User("go".into()), sub.clone(), sub];
        assert_eq!(doing(&entries, false), "Waiting for 2 subagents");
    }

    #[test]
    fn the_scrollbar_shows_where_the_screen_is_in_the_text() {
        let column = |total, up| {
            let area = Rect::new(0, 0, 3, 4);
            let mut buf = Buffer::empty(area);
            draw_scrollbar(&mut buf, area, total, up);
            (0..4)
                .map(|y| buf[(2, y)].symbol().to_string())
                .collect::<String>()
        };
        // Text that fits has none.
        assert_eq!(column(4, 0), "    ");
        // At the bottom, the thumb is at the bottom; scrolled to the top, at the top; a thumb is as long as the
        // screen is of the text.
        assert_eq!(column(8, 0), "││┃┃");
        assert_eq!(column(8, 4), "┃┃││");
        assert_eq!(column(8, 2), "│┃┃│");
        assert_eq!(column(100, 0), "│││┃");
        // An offset past the top draws as the top.
        assert_eq!(column(8, 50), "┃┃││");
    }

    #[test]
    fn the_heading_of_a_thought_being_written_changes_at_most_once_a_second() {
        let mut cache = DrawCache::default();
        let one = "One is done. Two";
        let two = "One is done. Two is done. Three";
        assert_eq!(cache.live_head(1, one).as_deref(), Some("One is done."));
        // A second sentence soon after waits.
        assert_eq!(cache.live_head(1, two).as_deref(), Some("One is done."));
        if let Some((_, _, since)) = &mut cache.head {
            *since -= HEAD_EVERY;
        }
        assert_eq!(cache.live_head(1, two).as_deref(), Some("Two is done."));
        // Another thought starts with its own heading at once.
        assert_eq!(
            cache.live_head(3, "New one. x").as_deref(),
            Some("New one.")
        );
    }
}
