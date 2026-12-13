//! A map of the chat's turns beside its timeline: a short mark for each message the person sent, which brings it
//! into view on a press, so a long chat can be crossed without scrolling through it.
//!
//! It stands on the left of the chat, in a strip of its own that the chat keeps clear, so its marks never sit on
//! the text and the column does not move when they appear. The mark under the pointer grows, its neighbours less,
//! and a card beside it reads the message's start and the start of the answer to it.

use opencode_kit::model::{Message, Part};
use rune::{El, Tx, col, el, row, text};
use session_view::palette::Pal;

use crate::host::Host;

/// Fewer messages than this need no map: they fit on a screen or two.
const FEWEST: usize = 4;
/// The most marks: a longer chat shows its latest.
const MOST: usize = 60;
/// How wide the strip the chat keeps clear for the map is.
pub const STRIP: f32 = 44.0;
/// How far the marks stand from the strip's left edge, so they do not touch the sidebar.
const INSET: f32 = 12.0;
/// The height of one mark's press area.
const ROW_H: f32 = 10.0;
/// How long a mark is at rest.
const MARK_W: f32 = 10.0;
/// How much of a message or an answer the card reads.
const PREVIEW_CHARS: usize = 220;
const PREVIEW_PARAGRAPHS: usize = 2;

#[derive(Default)]
pub struct State {
    /// The message whose mark is under the pointer.
    hovered: Option<String>,
}

/// One message the person sent, and what the card says about its turn.
#[derive(Debug, PartialEq)]
struct Turn {
    id: String,
    asked: String,
    answer: Answer,
}

#[derive(Debug, PartialEq)]
enum Answer {
    Text(String),
    Running,
    Empty,
}

/// The person's messages, oldest first, each with the start of the answer that followed it.
fn turns(s: &Host) -> Vec<Turn> {
    let mut out: Vec<(String, String, Vec<&str>)> = Vec::new();
    for m in &s.fold.transcript.messages {
        match m {
            Message::User { id, text } => out.push((id.clone(), text.clone(), Vec::new())),
            Message::Assistant(a) => {
                if let Some((_, _, said)) = out.last_mut() {
                    said.extend(a.parts.iter().filter_map(|p| match p {
                        Part::Text { text } => Some(text.as_str()),
                        _ => None,
                    }));
                }
            }
            _ => {}
        }
    }
    let last = out.len().saturating_sub(1);
    out.into_iter()
        .enumerate()
        .map(|(i, (id, asked, said))| {
            let answer = match preview(&said.join("\n\n")) {
                Some(t) => Answer::Text(t),
                None if i == last && s.live => Answer::Running,
                None => Answer::Empty,
            };
            Turn {
                id,
                asked: preview(crate::attach::without_labels(&asked)).unwrap_or_default(),
                answer,
            }
        })
        .collect()
}

/// The first paragraphs of `text`, each on one line, cut with an ellipsis when long; `None` when it says nothing.
fn preview(text: &str) -> Option<String> {
    let paragraphs: Vec<String> = text
        .trim()
        .split("\n\n")
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|p| !p.is_empty())
        .take(PREVIEW_PARAGRAPHS)
        .collect();
    if paragraphs.is_empty() {
        return None;
    }
    let joined = paragraphs.join("\n");
    if joined.chars().count() <= PREVIEW_CHARS {
        return Some(joined);
    }
    let cut: String = joined.chars().take(PREVIEW_CHARS - 3).collect();
    Some(format!("{}...", cut.trim_end()))
}

/// How long and how strong a mark is drawn, by how far it is from the one under the pointer.
fn look(distance: Option<usize>) -> (f32, f32, bool) {
    match distance {
        Some(0) => (2.6, 1.0, true),
        Some(1) => (1.7, 0.86, false),
        Some(2) => (1.25, 0.72, false),
        _ => (1.0, 0.58, false),
    }
}

/// The map, pinned to the left of the chat's area, in the strip it keeps clear.
pub fn view(s: &Host, p: &Pal) -> Option<El> {
    let all = turns(s);
    if all.len() < FEWEST || s.on_home() {
        return None;
    }
    let session = s.session_id().to_owned();
    let shown: Vec<Turn> = all.into_iter().rev().take(MOST).rev().collect();
    let hovered = s
        .rail
        .hovered
        .as_deref()
        .and_then(|h| shown.iter().position(|t| t.id == h));
    let marks = shown.iter().enumerate().map(|(i, turn)| {
        let (scale, opacity, strong) = look(hovered.map(|h| h.abs_diff(i)));
        let (session, row_key, id) = (session.clone(), format!("u-{}", turn.id), turn.id.clone());
        row()
            .key(format!("rail-{}", turn.id))
            .w(32.0)
            .h(ROW_H)
            .items_center()
            .role("button")
            .label(turn.asked.clone())
            .child(
                el().w(MARK_W * scale)
                    .h(2.0)
                    .radius(1.0)
                    .fill(if strong { p.text } else { p.muted })
                    .opacity(opacity),
            )
            .on_hover_change(move |s: &mut Host, inside, tx: &mut Tx| {
                let was = s.rail.hovered.clone();
                if inside {
                    s.rail.hovered = Some(id.clone());
                } else if s.rail.hovered.as_deref() == Some(id.as_str()) {
                    s.rail.hovered = None;
                }
                if s.rail.hovered != was {
                    tx.instant();
                }
            })
            .on_press_tx(move |_s: &mut Host, tx: &mut Tx| {
                tx.scroll_center_in(format!("scroll-{session}"), row_key.clone());
            })
    });
    let card = hovered.and_then(|i| shown.get(i).map(|t| card(p, t, i)));
    Some(
        el().pin(Some(INSET), Some(0.0), None, Some(0.0))
            .w(STRIP - INSET)
            .center_y()
            .child(col().key("turn-rail").children(marks).children(card)),
    )
}

/// The card beside the mark under the pointer: the message's start, then the answer's, fainter.
fn card(p: &Pal, turn: &Turn, i: usize) -> El {
    let (answer, color) = match &turn.answer {
        Answer::Text(t) => (t.clone(), p.muted),
        Answer::Running => (crate::words::running().to_owned(), p.faint),
        Answer::Empty => (
            crate::words::pick("Yanıt yok", "No answer").to_owned(),
            p.faint,
        ),
    };
    el().key("turn-rail-card")
        .pin(Some(34.0), Some(i as f32 * ROW_H - 8.0), None, None)
        .w(320.0)
        .px(12.0)
        .py(9.0)
        .radius(10.0)
        .fill(p.layer2)
        .border(1.0, p.border_muted)
        .shadow(2.0, 8.0, p.shadow)
        .child(
            col()
                .gap(8.0)
                .w_full()
                .child(
                    text(turn.asked.clone())
                        .font(crate::settings::view::style(12.5, 500.0))
                        .color(p.text)
                        .wrap()
                        .max_lines(2)
                        .w_full(),
                )
                .child(
                    text(answer)
                        .font(crate::settings::view::style(12.5, 400.0))
                        .color(color)
                        .wrap()
                        .max_lines(3)
                        .w_full(),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_message_the_person_sent_has_a_mark_with_its_start_and_its_answer_s() {
        let mut s = Host::for_test("/p");
        s.fold
            .user("\n  fix   the build\nplease\n\nsecond\n\nthird", 1);
        s.fold.user("and the docs", 2);
        let t = turns(&s);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].asked, "fix the build please\nsecond");
        assert_eq!(t[1].asked, "and the docs");
        assert_eq!(t[0].answer, Answer::Empty);
        s.live = true;
        assert_eq!(
            turns(&s)[1].answer,
            Answer::Running,
            "the last turn still runs"
        );
        assert_eq!(turns(&s)[0].answer, Answer::Empty);
    }

    #[test]
    fn a_long_preview_is_cut_with_an_ellipsis() {
        let long = "word ".repeat(100);
        let cut = preview(&long).unwrap();
        assert_eq!(cut.chars().count(), PREVIEW_CHARS);
        assert!(cut.ends_with("..."));
        assert_eq!(preview("  \n\n "), None);
    }

    #[test]
    fn the_mark_under_the_pointer_grows_most_and_its_neighbours_less() {
        assert_eq!(look(Some(0)).0, 2.6);
        assert!(look(Some(1)).0 > look(Some(2)).0);
        assert_eq!(look(Some(5)), look(None));
    }
}
