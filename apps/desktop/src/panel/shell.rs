//! A command the turn waits on, opened from the card of what runs: the whole command, which the card cuts to its
//! first line, and its output so far. Both are read from the chat's transcript, so they are what the chat shows.

use opencode_kit::model::{Message, Part, ToolStatus};
use rune::{El, ScrollSpec, TextStyle, col, el, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::words;

/// The command's first line, with a mark when more follows: the card and a heading have room for one.
pub fn first_line(command: &str) -> String {
    let mut lines = command
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty());
    let first = lines.next().unwrap_or("").trim_start().to_owned();
    if lines.next().is_some() {
        format!("{first} …")
    } else {
        first
    }
}

/// The call `call` of the open chat: its command, how it stands, and its output so far.
fn find<'a>(s: &'a Host, call: &str) -> Option<(&'a str, &'a ToolStatus, &'a str)> {
    s.fold
        .transcript
        .messages
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::Assistant(a) => a.parts.iter().find_map(|p| match p {
                Part::Tool {
                    id,
                    title,
                    status,
                    input,
                    metadata,
                    ..
                } if id == call => Some((
                    input["command"].as_str().unwrap_or(title.as_str()),
                    status,
                    metadata["output"].as_str().unwrap_or(""),
                )),
                _ => None,
            }),
            _ => None,
        })
}

/// The view, or none when the chat no longer has the call.
pub fn view(s: &Host, p: &Pal, call: &str) -> Option<El> {
    let (command, status, output) = find(s, call)?;
    let state = match status {
        ToolStatus::Pending | ToolStatus::Running => words::working(),
        ToolStatus::Completed => words::done(),
        ToolStatus::Error => words::failed(),
    };
    let mono = |size: f32| TextStyle::new(size, 400.0).mono();
    let out: El = if output.is_empty() {
        text(words::no_output())
            .font(TextStyle::new(12.0, 400.0))
            .color(p.faint)
    } else {
        text(output.to_owned())
            .font(mono(11.5))
            .color(p.text)
            .selectable(true)
    };
    Some(
        col()
            .key(format!("shell-view-{call}"))
            .w_full()
            .h_full()
            .child(super::background::detail_head(
                p,
                first_line(command),
                true,
                None,
            ))
            .child(
                text(state)
                    .font(TextStyle::new(11.5, 400.0))
                    .color(p.muted)
                    .px(12.0)
                    .py(8.0),
            )
            .child(
                el().key("shell-output")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .fill(p.bg_deep)
                    .scroll(ScrollSpec::stick_bottom())
                    .child(
                        col()
                            .w_full()
                            .padding(12.0)
                            .gap(12.0)
                            .child(
                                text(command.to_owned())
                                    .font(mono(11.5))
                                    .color(p.muted)
                                    .selectable(true),
                            )
                            .child(out),
                    ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::first_line;

    #[test]
    fn a_long_command_shows_its_first_line_and_says_more_follows() {
        assert_eq!(first_line("cargo test"), "cargo test");
        assert_eq!(
            first_line("\n  python3 - <<'EOF'\np='x'\nEOF\n"),
            "python3 - <<'EOF' …"
        );
    }
}
