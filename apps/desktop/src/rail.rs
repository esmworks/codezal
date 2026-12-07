//! A map of the chat's turns beside its timeline: a short mark for each message the person sent, which names it on
//! hover and brings it into view on a press, so a long chat can be crossed without scrolling through it.

use opencode_kit::model::Message;
use rune::{El, Tx, col, el};
use session_view::palette::Pal;

use crate::host::Host;

/// Fewer messages than this need no map: they fit on a screen or two.
const FEWEST: usize = 3;
/// The most marks: a longer chat shows its latest.
const MOST: usize = 60;

/// The person's messages, oldest first: their ids and their first lines.
fn turns(s: &Host) -> Vec<(String, String)> {
    s.fold
        .transcript
        .messages
        .iter()
        .filter_map(|m| match m {
            Message::User { id, text } => {
                let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                Some((id.clone(), line.chars().take(80).collect()))
            }
            _ => None,
        })
        .collect()
}

/// The map, pinned to the right edge of the chat's column.
pub fn view(s: &Host, p: &Pal) -> Option<El> {
    let all = turns(s);
    if all.len() < FEWEST || s.on_home() {
        return None;
    }
    let session = s.session_id().to_owned();
    let skip = all.len().saturating_sub(MOST);
    let marks = all.into_iter().skip(skip).map(|(id, line)| {
        let (session, row) = (session.clone(), format!("u-{id}"));
        // A press area taller than the mark, so it is easy to hit.
        el().key(format!("rail-{id}"))
            .w(20.0)
            .h(8.0)
            .center()
            .role("button")
            .label(line.clone())
            .help(line)
            .child(el().w(10.0).h(2.0).radius(1.0).fill(p.faint))
            .hover(p.hover)
            .radius(3.0)
            .on_press_tx(move |_s: &mut Host, tx: &mut Tx| {
                tx.scroll_center_in(format!("scroll-{session}"), row.clone());
            })
    });
    Some(
        el().pin(None, Some(0.0), Some(4.0), Some(0.0))
            .w(20.0)
            .center()
            .child(col().key("turn-rail").gap(2.0).children(marks)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_message_the_person_sent_has_a_mark_named_by_its_first_line() {
        let mut s = Host::for_test("/p");
        s.fold.user("\n  fix the build\nplease", 1);
        s.fold.user("and the docs", 2);
        let t = turns(&s);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].1, "  fix the build");
        assert_eq!(t[1].1, "and the docs");
    }
}
