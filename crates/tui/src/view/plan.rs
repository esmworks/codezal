//! The plan of the running turn, kept in sight under the line that says what the turn does, so it does not scroll
//! away with the calls that come after it.

use codezal_protocol::PlanEntry;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::cut_line;
use crate::app::Entry;
use crate::markdown::clean;
use crate::theme::{current as theme, fg};

/// The latest plan of the turn being run, the one after the last message sent; `None` when it has none.
pub(super) fn turn_plan(entries: &[Entry]) -> Option<&[PlanEntry]> {
    entries
        .iter()
        .rev()
        .take_while(|e| !matches!(e, Entry::User(_)))
        .find_map(|e| match e {
            Entry::Plan(p) if !p.is_empty() => Some(p.as_slice()),
            _ => None,
        })
}

/// The plan in at most `room` rows. Closed, one line: how many steps are done and the step being worked on (or the
/// next one). Opened, every step under it, those that do not fit counted on the last row.
pub(super) fn plan_lines(
    plan: &[PlanEntry],
    open: bool,
    room: usize,
    width: u16,
) -> Vec<Line<'static>> {
    let dim = fg(theme().dim);
    let done = plan.iter().filter(|p| p.status == "completed").count();
    let now = plan
        .iter()
        .find(|p| p.status == "in_progress")
        .or_else(|| plan.iter().find(|p| p.status != "completed"));
    let mut head = vec![
        Span::styled(if open { "  ▾ " } else { "  ▸ " }, dim),
        Span::styled(
            format!("Plan {done}/{}", plan.len()),
            Style::default().add_modifier(Modifier::BOLD),
        ),
    ];
    if let (false, Some(p)) = (open, now) {
        head.push(Span::styled(format!(" · {}", one_line(&p.content)), dim));
    }
    let mut lines = vec![cut_line(head, width as usize)];
    if !open {
        return lines;
    }
    let room = room.max(2) - 1;
    let shown = if plan.len() > room {
        room - 1
    } else {
        plan.len()
    };
    for p in &plan[..shown] {
        let (mark, style) = match p.status.as_str() {
            "completed" => ("[x]", dim),
            "in_progress" => ("[>]", Style::default().add_modifier(Modifier::BOLD)),
            _ => ("[ ]", Style::default()),
        };
        lines.push(cut_line(
            vec![Span::styled(
                format!("    {mark} {}", one_line(&p.content)),
                style,
            )],
            width as usize,
        ));
    }
    if shown < plan.len() {
        lines.push(Line::styled(
            format!("    … {} more", plan.len() - shown),
            dim,
        ));
    }
    lines
}

fn one_line(text: &str) -> String {
    clean(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(content: &str, status: &str) -> PlanEntry {
        PlanEntry {
            content: content.into(),
            priority: "medium".into(),
            status: status.into(),
        }
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn only_the_plan_of_the_turn_being_run_is_kept_in_sight() {
        let old = vec![step("old", "pending")];
        let new = vec![step("new", "pending")];
        let entries = vec![
            Entry::User("a".into()),
            Entry::Plan(old),
            Entry::User("b".into()),
            Entry::Agent("ok".into()),
        ];
        assert_eq!(turn_plan(&entries), None);
        let mut entries = entries;
        entries.push(Entry::Plan(new.clone()));
        entries.push(Entry::Agent("on".into()));
        assert_eq!(turn_plan(&entries), Some(new.as_slice()));
    }

    #[test]
    fn closed_it_names_the_step_worked_on_and_opened_it_lists_them() {
        let plan = vec![
            step("Read the code", "completed"),
            step("Fix the  bug\nfor good", "in_progress"),
            step("Test it", "pending"),
        ];
        assert_eq!(
            texts(&plan_lines(&plan, false, 10, 60)),
            ["  ▸ Plan 1/3 · Fix the bug for good"]
        );
        assert_eq!(
            texts(&plan_lines(&plan, true, 10, 60)),
            [
                "  ▾ Plan 1/3",
                "    [x] Read the code",
                "    [>] Fix the bug for good",
                "    [ ] Test it"
            ]
        );
        // With no room for every step, those left out are counted.
        assert_eq!(
            texts(&plan_lines(&plan, true, 3, 60)),
            ["  ▾ Plan 1/3", "    [x] Read the code", "    … 2 more"]
        );
    }
}
