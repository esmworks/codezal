//! Text picked in the timeline, asked about: while some of the chat is selected, a button over the composer puts it
//! there as a quote, each line after `> `, for the person to write their question under.

use rune::{El, SelectionChange, TextStyle, Tx, icon, row, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::icons;
use crate::words;

/// The most of a selection that goes in: a quote is for pointing at something, not for moving the chat.
const MOST: usize = 4000;

/// The timeline's selection changed: what it holds is kept once the press making it is over.
pub fn changed(s: &mut Host, change: &SelectionChange, tx: &mut Tx) {
    if change.dragging() {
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
    tx.focus("prompt", false);
    tx.instant();
}

/// The button over the composer, while something is selected and the list of suggestions is not there.
pub fn overlay(s: &Host, p: &Pal) -> Option<El> {
    if s.quote.is_none() || s.on_home() || crate::suggest::active(s).is_some() {
        return None;
    }
    let button = row()
        .key("quote-selection")
        .h(30.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .fill(p.layer2)
        .border(1.0, p.border)
        .shadow(2.0, 10.0, p.shadow)
        .hover(p.hover)
        .role("button")
        .label(words::quote_selection())
        // The press leaves the selection there, so the button still has it to quote.
        .keeps_text_selection()
        .child(icon(&icons::QUOTE, 14.0).color(p.muted))
        .child(
            text(words::quote_selection())
                .font(TextStyle::new(13.0, 500.0))
                .color(p.text),
        )
        .on_press_tx(quote);
    // Asking about it apart, without interrupting the chat's work, is for Codezal's own agent.
    let side = (!s.foreign()).then(|| {
        row()
            .key("quote-side")
            .h(30.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(8.0)
            .fill(p.layer2)
            .border(1.0, p.border)
            .shadow(2.0, 10.0, p.shadow)
            .hover(p.hover)
            .role("button")
            .label(words::side_chat())
            .keeps_text_selection()
            .child(icon(&icons::MESSAGE, 14.0).color(p.muted))
            .child(
                text(words::side_chat())
                    .font(TextStyle::new(13.0, 500.0))
                    .color(p.text),
            )
            .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                let quote = s.quote.clone();
                crate::side::open(s, quote.as_deref());
                tx.focus("side-input", false);
                tx.instant();
            })
    });
    Some(
        row()
            .above("composer", 8.0)
            .gap(8.0)
            .child(button)
            .children(side),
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
}
