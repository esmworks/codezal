//! The cards beside an open chat while the side panel is closed: what the folder is (its branch and changes, with
//! the ways into them), and how much of the plan the provider still allows. They take a column of their own, so a
//! message never runs under them, and they leave when the chat would get too narrow.

mod env;
mod plans;
pub mod quota;
pub mod work;

use rune::{El, TextStyle, Tx, col, el, icon, row, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::icons;

/// The column's width, with the gap it keeps from the window's edge.
const WIDTH: f32 = 314.0;
/// The least room the chat area needs before the cards come in beside it.
const ROOM: f32 = 980.0;

/// Which cards are folded to their title.
#[derive(Default)]
pub struct State {
    env_shut: bool,
    quota_shut: bool,
    work_shut: bool,
    pub quota: quota::Quota,
    pub work: work::Work,
}

/// Whether the cards stand beside the chat, given the width the chat area has.
pub fn shown(s: &Host, room: f32) -> bool {
    !s.panel.open && room >= ROOM && !s.cwd.is_empty()
}

/// Looks at the folder of a chat that was just opened, so its card is not empty until the agent's first turn, and
/// keeps the running times moving. True when the cards are to be drawn again.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    if !s.on_home() && !s.cwd.is_empty() && s.panel.changes.cwd.as_deref() != Some(s.cwd.as_str()) {
        let wake = s.waker.clone();
        let cwd = s.cwd.clone();
        s.panel.changes.refresh(&cwd, wake.as_ref());
    }
    quota::tick(s);
    work::tick(s, tx)
}

pub fn column(s: &Host, p: &Pal) -> El {
    col()
        .key("cards")
        .w(WIDTH)
        .h_full()
        .pt(12.0)
        .pr(18.0)
        .gap(10.0)
        .child(env::view(s, p))
        .children(work::view(s, p))
        .children(quota::view(s, p))
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

/// A card: its title row, which folds it, a line under it that stays while folded, and what it holds while open.
fn card(
    p: &Pal,
    key: &str,
    head: Vec<El>,
    under: Option<El>,
    shut: bool,
    fold: fn(&mut State),
    body: Vec<El>,
) -> El {
    let chevron = if shut {
        &icons::CHEVRON_RIGHT
    } else {
        &icons::CHEVRON_DOWN
    };
    let title = row()
        .key(format!("{key}-fold"))
        .w_full()
        .px(14.0)
        .pt(12.0)
        .pb(if under.is_some() { 4.0 } else { 12.0 })
        .gap(8.0)
        .center_y()
        .children(head)
        .child(el().grow(1.0))
        .child(icon(chevron, 13.0).color(p.faint))
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            fold(&mut s.cards);
            tx.instant();
        });
    col()
        .key(key.to_owned())
        .w_full()
        .radius(14.0)
        .fill(p.layer1)
        .border(1.0, p.border)
        .clip_rounded(14.0)
        .child(title)
        .children(under)
        .children(body)
}

fn title(p: &Pal, said: &str) -> El {
    text(said.to_owned()).font(style(14.0, 600.0)).color(p.text)
}

/// The line between a card's title and what it holds.
fn rule(p: &Pal) -> El {
    el().w_full().h(1.0).fill(p.border_muted)
}
