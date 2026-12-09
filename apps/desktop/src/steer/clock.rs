//! How long the open chat's running step has taken, for the line under the composer. The timeline's status says
//! only what the turn waits on ("Waiting for shell"), so a command that hangs reads the same as one about to end;
//! the time it has run tells them apart.
//!
//! A call is timed from when the window first sees it running, which for a chat opened mid-call is later than it
//! started.

use std::collections::HashMap;

use opencode_kit::model::{Message, Part, ToolStatus};

use crate::host::Host;

/// A step shorter than this is not told: most end before anyone wonders.
pub(super) const TOLD_AFTER_MS: i64 = 30_000;

const MINUTE_MS: i64 = 60_000;

/// When the window first saw each running call of the open chat, by its id.
#[derive(Default)]
pub struct Clock {
    seen: HashMap<String, i64>,
}

/// The open chat's running calls, with their titles: those of its last reply, which a message sent into the turn
/// may stand after.
fn running(s: &Host) -> Vec<(&str, &str)> {
    let reply = s
        .fold
        .transcript
        .messages
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::Assistant(a) => Some(a),
            _ => None,
        });
    let Some(reply) = reply else {
        return Vec::new();
    };
    reply
        .parts
        .iter()
        .filter_map(|p| match p {
            Part::Tool {
                id,
                title,
                status: ToolStatus::Running | ToolStatus::Pending,
                ..
            } => Some((id.as_str(), title.as_str())),
            _ => None,
        })
        .collect()
}

/// Notes the calls running now and forgets those that ended.
pub(super) fn see(s: &mut Host) {
    if !s.live {
        s.steer.clock.seen.clear();
        return;
    }
    let now = s.now_ms;
    let ids: Vec<String> = running(s)
        .into_iter()
        .map(|(id, _)| id.to_owned())
        .collect();
    let seen = &mut s.steer.clock.seen;
    seen.retain(|id, _| ids.contains(id));
    for id in ids {
        seen.entry(id).or_insert(now);
    }
}

/// The running call that has taken longest, with its title and how long it has run at `now`.
pub(super) fn longest(s: &Host, now: i64) -> Option<(String, i64)> {
    if !s.live {
        return None;
    }
    running(s)
        .into_iter()
        .filter_map(|(id, title)| {
            let at = *s.steer.clock.seen.get(id)?;
            Some((title.to_owned(), now - at))
        })
        .max_by_key(|(_, took)| *took)
}

/// What the line says about the step at `now`, once it has run long enough to be told.
pub(super) fn told(s: &Host, now: i64) -> Option<String> {
    let (title, took) = longest(s, now)?;
    (took >= TOLD_AFTER_MS).then(|| super::words::step_took(&span(took), &shortened(&title)))
}

/// In how many milliseconds what the line says about the step changes.
pub(super) fn next_change(s: &Host, now: i64) -> Option<i64> {
    let (_, took) = longest(s, now)?;
    Some(if took < TOLD_AFTER_MS {
        TOLD_AFTER_MS - took
    } else if took < MINUTE_MS {
        1000 - took % 1000
    } else {
        MINUTE_MS - took % MINUTE_MS
    })
}

/// A time span as the line reads it: seconds under a minute, then minutes, then hours and minutes.
fn span(ms: i64) -> super::words::Span {
    let secs = ms / 1000;
    if secs < 60 {
        super::words::Span::Seconds(secs)
    } else if secs < 3600 {
        super::words::Span::Minutes(secs / 60)
    } else {
        super::words::Span::Hours(secs / 3600, secs / 60 % 60)
    }
}

/// A call's title cut to what fits beside the time on one line.
fn shortened(title: &str) -> String {
    const MAX: usize = 80;
    let title = title.lines().next().unwrap_or_default().trim();
    if title.chars().count() <= MAX {
        return title.to_owned();
    }
    let mut cut: String = title.chars().take(MAX - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_read_in_the_largest_unit_that_fits() {
        assert_eq!(span(45_000), super::super::words::Span::Seconds(45));
        assert_eq!(
            span(9 * MINUTE_MS + 30_000),
            super::super::words::Span::Minutes(9)
        );
        assert_eq!(span(65 * MINUTE_MS), super::super::words::Span::Hours(1, 5));
    }

    #[test]
    fn a_long_title_is_cut_to_one_line() {
        assert_eq!(shortened("cargo test\nmore"), "cargo test");
        let long = "x".repeat(200);
        assert_eq!(shortened(&long).chars().count(), 80);
    }
}
