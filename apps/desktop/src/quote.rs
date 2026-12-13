//! Text picked in the timeline, asked about: once some of the chat is selected, a small bar over it puts it in the
//! composer as a quote, each line after `> `, for the person to write their question under, or opens a side chat on it.

use rune::{Cx, El, SelectionChange, TextStyle, Tx, icon, row, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::icons;
use crate::words;

/// The most of a selection that goes in: a quote is for pointing at something, not for moving the chat.
const MOST: usize = 4000;

/// The timeline's selection changed: what it holds is kept once the press making it is over.
pub fn changed(s: &mut Host, change: &SelectionChange, tx: &mut Tx) {
    // A new press is making another selection: the bar waits for it, rather than follow the drag holding the old one.
    if change.dragging() {
        if s.quote.take().is_some() {
            tx.instant();
        }
        return;
    }
    let picked = change
        .selection()
        .map(|sel| sel.text().trim().to_owned())
        .filter(|t| !t.is_empty());
    if picked != s.quote {
        s.quote = picked;
        tx.instant();
    }
}

/// The selection as a quote, ahead of what the composer holds.
fn quoted(picked: &str, typed: &str) -> String {
    let mut cut = picked;
    if cut.len() > MOST {
        let mut end = MOST;
        while !cut.is_char_boundary(end) {
            end -= 1;
        }
        cut = &cut[..end];
    }
    let block: Vec<String> = cut.lines().map(|l| format!("> {l}")).collect();
    let block = block.join("\n");
    if typed.trim().is_empty() {
        format!("{block}\n\n")
    } else {
        format!("{block}\n\n{typed}")
    }
}

fn quote(s: &mut Host, tx: &mut Tx) {
    let Some(picked) = s.quote.take() else {
        return;
    };
    let new = quoted(&picked, &s.edit.text);
    let caret = new.len();
    s.edit.replace_text(new);
    s.edit.set_caret(caret);
    s.edit.focused = true;
    // Its job done, the highlight would only hold the bar open over what was already taken.
    tx.clear_text_selection();
    tx.focus("prompt", false);
    tx.instant();
}

fn side(s: &mut Host, tx: &mut Tx) {
    let quote = s.quote.take();
    crate::side::open(s, quote.as_deref());
    tx.clear_text_selection();
    tx.focus("side-input", false);
    tx.instant();
}

/// Where the bar goes for the selection's line boxes, while some of them are in the timeline's
/// `view` (`[x, y, w, h]`): over the first line in sight, or under the last when the bar would run
/// into the top of the view. `None` once the selection has scrolled out of sight.
fn place(lines: &[[f32; 4]], view: [f32; 4], width: f32, window_w: f32) -> Option<(f32, f32)> {
    let (top, bottom) = (view[1] + TOP_ROOM, view[1] + view[3]);
    let mut seen = lines
        .iter()
        .copied()
        .filter(|r| r[1] + r[3] > top && r[1] < bottom);
    let first = seen.next()?;
    let last = seen.next_back().unwrap_or(first);
    let over = first[1] - GAP - HEIGHT;
    let y = if over >= top {
        over
    } else {
        last[1] + last[3] + GAP
    };
    let x = first[0].min(window_w - width - EDGE).max(EDGE);
    Some((x, y))
}

/// The bar's height: its buttons and the padding around them.
const HEIGHT: f32 = 32.0;
/// Between the bar and the line it stands over.
const GAP: f32 = 6.0;
/// The bar's least room from the window's sides.
const EDGE: f32 = 8.0;
/// The top of the timeline the session's header covers: a bar there would sit over the title.
const TOP_ROOM: f32 = 48.0;

fn button(
    key: &'static str,
    glyph: &'static rune::Icon,
    label: &'static str,
    tip: &'static str,
    p: &Pal,
) -> El {
    row()
        .key(key)
        .h(26.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .hover(p.hover)
        .role("button")
        .label(tip)
        // The press leaves the selection there, so the button still has it to quote.
        .keeps_text_selection()
        .child(icon(glyph, 13.0).color(p.muted))
        .child(text(label).font(TextStyle::new(12.5, 500.0)).color(p.text))
}

/// The small bar over the selected text, once the press making it is over: reply quoting it, or,
/// for Codezal's own agent, ask about it in a side chat without interrupting the chat's work.
pub fn overlay(s: &Host, p: &Pal, cx: &Cx<Host>) -> Option<El> {
    if s.quote.is_none() || s.on_home() || crate::suggest::active(s).is_some() {
        return None;
    }
    let view = cx.layout(&format!("scroll-{}", s.session_id()))?;
    let width = cx.layout("selection-bar").map_or(200.0, |r| r[2]);
    let (x, y) = place(&cx.selection_rects(), view, width, cx.window_size().0)?;
    let side = (!s.foreign()).then(|| {
        button(
            "quote-side",
            &icons::MESSAGE,
            words::side_chat(),
            words::side_chat_tip(),
            p,
        )
        .on_press_tx(side)
    });
    Some(
        row()
            .key("selection-bar")
            .absolute(x, y)
            .padding(3.0)
            .gap(2.0)
            .radius(8.0)
            .fill(p.layer2)
            .border(1.0, p.border)
            .shadow(2.0, 10.0, p.shadow)
            .role("toolbar")
            .children(side)
            .child(
                button(
                    "quote-selection",
                    &icons::QUOTE,
                    words::reply(),
                    words::reply_tip(),
                    p,
                )
                .on_press_tx(quote),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_goes_in_as_a_quote_ahead_of_what_is_typed() {
        assert_eq!(quoted("one\ntwo", ""), "> one\n> two\n\n");
        assert_eq!(quoted("one", "why?"), "> one\n\nwhy?");
    }

    #[test]
    fn a_long_selection_is_cut_on_a_character() {
        let long = "ş".repeat(MOST);
        let q = quoted(&long, "");
        assert!(q.len() <= MOST + 4 && q.starts_with("> ş"));
    }

    const VIEW: [f32; 4] = [0.0, 50.0, 800.0, 600.0];

    #[test]
    fn the_bar_stands_over_the_first_line_in_sight() {
        let lines = [[120.0, 300.0, 200.0, 20.0], [100.0, 320.0, 300.0, 20.0]];
        assert_eq!(
            place(&lines, VIEW, 180.0, 1000.0),
            Some((120.0, 300.0 - GAP - HEIGHT))
        );
    }

    #[test]
    fn under_the_header_the_bar_goes_below_the_selection() {
        let lines = [[120.0, 110.0, 200.0, 20.0], [100.0, 130.0, 300.0, 20.0]];
        assert_eq!(
            place(&lines, VIEW, 180.0, 1000.0),
            Some((120.0, 150.0 + GAP))
        );
    }

    #[test]
    fn the_bar_stays_inside_the_window_and_goes_with_the_selection_out_of_sight() {
        let near_edge = [[950.0, 300.0, 40.0, 20.0]];
        assert_eq!(
            place(&near_edge, VIEW, 180.0, 1000.0),
            Some((1000.0 - 180.0 - EDGE, 300.0 - GAP - HEIGHT))
        );
        let scrolled_away = [[120.0, 700.0, 200.0, 20.0]];
        assert_eq!(place(&scrolled_away, VIEW, 180.0, 1000.0), None);
    }
}
