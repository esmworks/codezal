//! The transcript as drawn: each item's lines kept until it changes, which rows reach the screen, and what a
//! click on a row does.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use codezal_protocol::ToolCallStatus;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::entries::{entry_lines, explored_lines, steps_lines, subagent_row};
use super::hang::hang;
use super::thought::{headline, thought_lines};
use crate::app::{App, Entry};
use crate::groups::{self, Item};
use crate::markdown::Blocks;

/// The shortest time between two headings of a thought being written.
pub(super) const HEAD_EVERY: Duration = Duration::from_secs(1);

/// Columns kept clear on each side of every entry's text, so the answers line up with the text of your messages
/// inside their panel instead of starting at the terminal's edge.
pub(super) const INSET: u16 = 1;

/// An item of the transcript as last drawn: its lines, the panel behind them if any, and its height at `width`.
pub(super) struct Drawn {
    item: Item,
    /// The entries it draws, as they were.
    entries: Vec<Entry>,
    width: u16,
    expanded: bool,
    pub(super) lines: Vec<Line<'static>>,
    pub(super) panel: Option<Color>,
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
pub(super) struct Place {
    /// On the first row: how many subagents the list holds, how many of them work and how many wait for a free
    /// place, as only a few run at once.
    pub(super) head: Option<(usize, usize, usize)>,
    pub(super) last: bool,
    /// Whole seconds a working subagent has worked, so its row is drawn again as they pass.
    pub(super) secs: Option<u64>,
}

/// The place of each subagent's row, `None` for every other entry.
fn places(entries: &[Entry]) -> Vec<Option<Place>> {
    let mut out = vec![None; entries.len()];
    let mut i = 0;
    while let Some(entry) = entries.get(i) {
        if !entry.is_subagent() {
            i += 1;
            continue;
        }
        let end = entries
            .iter()
            .enumerate()
            .skip(i)
            .find(|(_, e)| !e.is_subagent())
            .map_or(entries.len(), |(j, _)| j);
        let count = |want: ToolCallStatus| {
            entries
                .get(i..end)
                .unwrap_or_default()
                .iter()
                .filter(|e| matches!(e, Entry::Tool { status, .. } if *status == want))
                .count()
        };
        let (working, waiting) = (
            count(ToolCallStatus::InProgress),
            count(ToolCallStatus::Pending),
        );
        for (j, slot) in out.iter_mut().enumerate().take(end).skip(i) {
            let secs = match entries.get(j) {
                Some(Entry::Tool {
                    status: ToolCallStatus::InProgress,
                    started: Some(t),
                    ..
                }) => Some(t.elapsed().as_secs()),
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
    pub(super) drawn: Vec<Drawn>,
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
    pub(super) fn update(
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
            let Some(slice) = entries.get(range.clone()) else {
                continue;
            };
            let place = match item {
                Item::One(j) => places.get(j).cloned().flatten(),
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
                (Item::One(j), None) => match entries.get(*j) {
                    Some(Entry::Thought(t)) => Some((*j, t)),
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
                    && d.entries.as_slice() == slice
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
                (Item::One(j), place, _) => {
                    let Some(entry) = entries.get(*j) else {
                        continue;
                    };
                    match place {
                        Some(p) => (subagent_row(entry, p, expanded, inner), None),
                        None => entry_lines(entry, &mut blocks, expanded, inner),
                    }
                }
                (Item::Explored { open, .. }, _, _) => (
                    explored_lines(slice, *open, self.thoughts)
                        .into_iter()
                        .flat_map(|l| hang(l, inner as usize))
                        .collect(),
                    None,
                ),
                (Item::Steps { open, .. }, _, _) => (steps_lines(slice, *open, turn_took), None),
            };
            let pad = usize::from(panel.is_some());
            let gap = place.as_ref().map_or(1, |p| usize::from(p.last));
            let content = Paragraph::new(lines.clone())
                .wrap(Wrap { trim: false })
                .line_count(inner);
            let d = Drawn {
                item,
                entries: slice.to_vec(),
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
    pub(super) fn targets(&self, first: usize, skip: usize, height: usize) -> Vec<Option<Target>> {
        let mut out = Vec::with_capacity(height);
        for (i, d) in self.drawn.iter().enumerate().skip(first) {
            let from = if i == first { skip } else { 0 };
            for r in from..d.rows {
                if out.len() == height {
                    return out;
                }
                let heading = d.place.as_ref().is_some_and(|p| p.head.is_some()) && r == 0;
                out.push(match (d.entries.first(), &d.place, &d.toggle) {
                    (_, _, Some(key)) if r < d.content => Some(Target::Toggle(key.clone())),
                    (Some(Entry::Tool { id, .. }), Some(_), _) if !heading && r < d.content => {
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
    pub(super) fn row_of(&self, key: &str) -> Option<usize> {
        let i = self
            .drawn
            .iter()
            .position(|d| d.toggle.as_deref() == Some(key))?;
        Some(self.drawn.get(..i)?.iter().map(|d| d.rows).sum())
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
pub(super) fn held(app: &App, cache: &DrawCache) -> Option<(usize, usize)> {
    let (key, row) = app.hold.borrow_mut().take()?;
    Some((cache.row_of(&key)?, row))
}

/// The scroll offset that keeps a group's first row where it was clicked, `row` rows below the screen's top, now
/// that it opened or closed: opening it would otherwise push it up as the rows under it grow from the bottom.
pub(super) fn hold(total: usize, at: usize, row: usize, height: usize) -> usize {
    (total + row)
        .saturating_sub(height + at)
        .min(total.saturating_sub(height))
}

/// The scroll offset from the bottom to draw with, and keep. While you read further up, text added below would
/// push what you read up the screen, so the offset grows by the rows added and the screen stays put; rows taken
/// away below, as a finished turn's work folds, shrink it the same way. It is then
/// capped at the top and kept capped, so a wheel spun past the top owes nothing when it turns back.
pub(super) fn settle_scroll(up: usize, rows_before: usize, rows: usize, height: usize) -> usize {
    let mut up = up;
    if up > 0 && rows_before > 0 {
        // Rows taken away, as a turn's work folds once it ends, are taken from the offset the same way.
        up = up.saturating_add(rows).saturating_sub(rows_before);
    }
    up.min(rows.saturating_sub(height))
}

/// Which rows to draw: the entries from `first` on, skipping `skip` rows of the first.
pub(super) fn window(rows: &[usize], height: usize, up: usize) -> (usize, usize) {
    let total: usize = rows.iter().sum();
    let top = total.saturating_sub(height).saturating_sub(up);
    let mut first = 0;
    let mut above = 0;
    while let Some(&item_rows) = rows.get(first) {
        if above + item_rows > top {
            break;
        }
        above += item_rows;
        first += 1;
    }
    (first, top - above)
}

/// Draws the entries that reach `area`, each in its own rows: the panel's background first, then its text, which
/// is scrolled when the entry starts above the screen.
pub(super) fn draw_transcript(
    buf: &mut Buffer,
    area: Rect,
    drawn: &[Drawn],
    first: usize,
    skip: usize,
) {
    let height = area.height as usize;
    let mut y = 0usize;
    for (i, d) in drawn.get(first..).unwrap_or_default().iter().enumerate() {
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

#[cfg(test)]
mod tests {
    use super::*;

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
