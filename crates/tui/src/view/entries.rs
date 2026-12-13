//! The lines of each kind of entry: messages, tool calls with their output or changes, groups of calls, the
//! banner, and a subagent's row with its own calls.

use std::time::Duration;

use codezal_protocol::{ToolCallStatus, ToolKind};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::hang::{hang, one_row};
use super::thought::headline;
use super::transcript::Place;
use super::{cut, cut_line, turn_label};
use crate::app::Entry;
use crate::groups;
use crate::markdown::{clean, plain, render_cached, Blocks};
use crate::theme::{current as theme, fg};

/// Output lines shown under a tool call until the output is expanded.
const TOOL_PREVIEW_LINES: usize = 3;

pub(super) fn entry_lines(
    e: &Entry,
    blocks: &mut Blocks,
    expanded: bool,
    width: u16,
) -> (Vec<Line<'static>>, Option<Color>) {
    let dim = fg(theme().dim);
    match e {
        Entry::User(t) => (plain(t, Style::default()), Some(theme().user)),
        // Not the person's words: drawn dim, with the bar of what the agent says.
        Entry::News(t) => (plain(t, dim), Some(theme().dim)),
        Entry::Agent(t) => (render_cached(t, blocks), None),
        Entry::Thought(t) => (plain(t, dim.add_modifier(Modifier::ITALIC)), None),
        Entry::Tool { .. } => {
            let width = width as usize;
            // The call's line and, with Ctrl+O, its whole output go on under their text; a preview row is cut.
            let lines = tool_lines(e, expanded)
                .into_iter()
                .enumerate()
                .flat_map(|(i, l)| match i == 0 || expanded {
                    true => hang(l, width),
                    false => vec![one_row(l, width)],
                })
                .collect();
            (lines, None)
        }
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
pub(super) const WORDMARK: [&str; 4] = [
    "             ▄                ▄",
    "█▀▀▀ █▀▀█ █▀▀█ █▀▀█ ▀▀█▀ ▀▀▀█ █",
    "█    █  █ █  █ █▀▀▀ ▄▀   █▀▀█ █",
    "▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀",
];

/// The word, the version at its foot and the help below, each in the middle of the screen. A screen too narrow
/// for the word gets it as plain text; a help line too long for `width` is cut short rather than wrapped.
pub(super) fn banner_lines(width: u16, note: Option<&str>) -> Vec<Line<'static>> {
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
    if let Some(note) = note {
        let note = cut(note, width);
        let pad = width.saturating_sub(note.chars().count()) / 2;
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(pad)),
            Span::styled(note, fg(theme().accent)),
        ]));
    }
    lines
}

/// The `/help` list with each row cut to `width`: a wrapped row would start its second line under the names.
pub(super) fn help_lines(text: &str, width: u16) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    clean(text)
        .lines()
        .map(|l| Line::styled(cut(l, width as usize), dim))
        .collect()
}

/// `/diff`'s changes: a file's first line in the accent colour, its other header lines and hunk lines dim, added
/// lines green and removed ones red, then the untracked files.
pub(super) fn git_diff_lines(shown: &crate::gitdiff::Shown) -> Vec<Line<'static>> {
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
/// searching and fetching, and a command that only looked, show only how much they got, since the model read it,
/// not you; other output shows its start. Ctrl+O shows all of it.
pub(super) fn tool_lines(e: &Entry, expanded: bool) -> Vec<Line<'static>> {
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
        about,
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
    // A command the model said what it does for is headed by that, with the command itself under it.
    if !about.is_empty() {
        head.truncate(1);
        head.push(Span::styled(
            clean(about),
            Style::default().add_modifier(Modifier::BOLD),
        ));
    }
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
    if !about.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("  ", dim),
            Span::styled(format!("$ {}", clean(title)), dim),
        ]));
    }
    lines.extend(subagent_lines(children, *status, expanded));

    if out.is_empty() || (quiet && !expanded) {
        return lines;
    }
    let tail = failed || *kind == Some(ToolKind::Execute);
    // A preview leaves out blank lines: they would take one of its few rows and show nothing.
    let solid: Vec<(usize, &str)> = out
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, l)| expanded || !l.trim().is_empty())
        .collect();
    if solid.is_empty() {
        return lines;
    }
    let (shown, hidden): (&[(usize, &str)], Option<String>) =
        if expanded || solid.len() <= TOOL_PREVIEW_LINES {
            (&solid, None)
        } else if tail {
            let shown = solid
                .get(solid.len() - TOOL_PREVIEW_LINES..)
                .unwrap_or_default();
            let earlier = shown.first().map_or(0, |(n, _)| *n);
            (shown, Some(format!("… {earlier} earlier lines")))
        } else {
            let shown = solid.get(..TOOL_PREVIEW_LINES).unwrap_or_default();
            let more = out.len() - shown.last().map_or(0, |(n, _)| *n) - 1;
            (shown, Some(format!("… {more} more lines")))
        };
    // Lines left out are counted where they were: above the end of a command's output, below the start of the rest.
    let mut body: Vec<Line<'static>> = Vec::new();
    if let (true, Some(h)) = (tail, &hidden) {
        body.push(Line::styled(h.clone(), dim));
    }
    // A preview is drawn dim, as it is a glimpse; the whole output in the terminal's own colour.
    let style = if expanded { Style::default() } else { dim };
    body.extend(
        shown
            .iter()
            .map(|(_, l)| Line::styled(l.to_string(), style)),
    );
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
pub(super) const DIFF_PREVIEW_LINES: usize = 12;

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
    let mut lines: Vec<Line<'static>> = change
        .lines
        .iter()
        .take(shown)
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

/// Calls that only looked around, on one line: what they looked at, counted. While one runs it shows under the
/// line; opened, each call and the thoughts between them do.
pub(super) fn explored_lines(entries: &[Entry], open: bool, thoughts: bool) -> Vec<Line<'static>> {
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
                about,
                ..
            } => {
                let mut spans = vec![prefix()];
                let mut head = tool_head(title, *kind, *status);
                // A command the model said what it does for is listed as that.
                if !about.is_empty() {
                    head.truncate(1);
                    head.push(Span::raw(clean(about)));
                }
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
pub(super) fn steps_lines(
    entries: &[Entry],
    open: bool,
    took: Option<Duration>,
) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    // What the model wrote along the way stays in sight on its own, so it is not a step the line counts.
    let steps = entries
        .iter()
        .filter(|e| {
            matches!(e, Entry::Tool { .. } | Entry::Thought(_))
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
    for c in children.iter().skip(skip) {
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
pub(super) fn subagent_row(
    e: &Entry,
    place: &Place,
    expanded: bool,
    width: u16,
) -> Vec<Line<'static>> {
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
pub(super) fn clock(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}
