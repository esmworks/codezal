//! Drawing the settings screen: the list of pages on the left, the page on the right, and the pieces every page
//! is made of: a titled card of rows, each a label, a line about it and its control.

use rune::{El, ScrollSpec, TextStyle, Tx, col, el, icon, row, text, text_input};
use rune_kit::Switch;
use session_view::palette::{Pal, kit};

use super::{Group, Page, words};
use crate::host::Host;
use crate::icons;

/// The width of the list of pages.
const NAV_W: f32 = 250.0;
/// The widest a page's column grows.
const PAGE_W: f32 = 760.0;

pub fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

fn nav_item(p: &Pal, page: Page, current: bool) -> El {
    let mut item = row()
        .key(format!("settings-nav-{}", page.key()))
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(9.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .child(icon(page.icon(), 15.0).color(if current { p.text } else { p.muted }))
        .child(
            text(page.title().to_owned())
                .font(style(13.0, if current { 500.0 } else { 400.0 }))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| super::show(s, page, tx));
    if current {
        item = item.fill(p.layer2).shadow(1.0, 2.0, p.shadow);
    }
    item
}

fn nav(s: &Host, p: &Pal) -> El {
    let back = row()
        .key("settings-back")
        .w_full()
        .h(32.0)
        .px(8.0)
        .gap(9.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .child(icon(&icons::CHEVRON_LEFT, 15.0).color(p.muted))
        .child(
            text(words::back().to_owned())
                .font(style(14.0, 400.0))
                .color(p.text),
        )
        .on_press_tx(|s: &mut Host, tx: &mut Tx| super::close(s, tx));
    let search = row()
        .key("settings-search-box")
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .radius(8.0)
        .center_y()
        .fill(p.layer1)
        .border(1.0, p.border_muted)
        .child(icon(&icons::SEARCH, 14.0).color(p.faint))
        .child(
            text_input(&s.settings.search, style(13.0, 400.0))
                .key("settings-search")
                .single_line()
                .label(words::search())
                .placeholder(words::search(), p.faint)
                .color(p.text)
                .on_edit(|s: &mut Host| &mut s.settings.search)
                // Escape empties the search first, then leaves the settings.
                .on_escape(|s: &mut Host, tx: &mut Tx| {
                    if s.settings.search.text.is_empty() {
                        super::close(s, tx);
                    } else {
                        s.settings.search = rune::TextEdit::new("");
                        tx.instant();
                    }
                })
                .grow(1.0)
                .min_w(0.0),
        );
    let query = s.settings.search.text.clone();
    let mut groups: Vec<El> = Vec::new();
    for g in Group::ALL {
        let pages: Vec<Page> = Page::ALL
            .into_iter()
            .filter(|p| p.group() == g && p.matches(&query))
            .collect();
        if pages.is_empty() {
            continue;
        }
        let mut group = col().w_full().gap(1.0).child(
            text(words::upper(g.title()))
                .font(style(11.5, 500.0))
                .color(p.faint)
                .px(8.0)
                .pb(4.0),
        );
        for page in pages {
            group = group.child(nav_item(p, page, page == s.settings.page));
        }
        groups.push(group);
    }
    if groups.is_empty() {
        groups.push(
            text(words::nothing_found().to_owned())
                .font(style(12.5, 400.0))
                .color(p.faint)
                .px(8.0),
        );
    }
    col()
        .key("settings-nav")
        .w(NAV_W)
        .h_full()
        .fill(p.bg_deep)
        .border(1.0, p.border_muted)
        .px(12.0)
        .pt(46.0)
        .pb(14.0)
        .gap(14.0)
        .child(back)
        .child(search)
        .child(
            el().w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                // Its own height, not the viewport's, so a short window scrolls the list (see `view`).
                .child(col().w_full().self_start().gap(14.0).children(groups)),
        )
}

pub fn view(s: &Host, p: &Pal) -> El {
    let page = s.settings.page;
    let body = match page {
        Page::General => super::general::view(s, p),
        Page::Shortcuts => super::shortcuts::view(p),
        Page::Personal => super::personal::view(s, p),
        Page::Model => super::model::view(s, p),
        Page::Connection => super::connection::view(s, p),
        Page::Diagnostics => super::diagnostics::view(s, p),
        Page::Services => super::services::view(s, p),
        Page::Agents => super::subagents::view(s, p),
        Page::Memory => super::memory::view(s, p),
        Page::Skills => super::skills::view(s, p),
        Page::Usage => super::usage::view(s, p),
        Page::Archive => super::archive::view(s, p),
    };
    let column = col()
        .key(format!("settings-page-{}", page.key()))
        .w_full()
        .max_w(PAGE_W)
        .gap(26.0)
        .child(
            text(page.title().to_owned())
                .font(style(20.0, 600.0))
                .color(p.text),
        )
        .children(body);
    row()
        .key("settings")
        .w_full()
        .h_full()
        .fill(p.bg_base)
        .child(nav(s, p))
        .child(
            el().key("settings-scroll")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    // The viewport lays its content out as a row, which would stretch the page to the window's
                    // height and leave nothing to scroll; it keeps its own height instead.
                    col()
                        .w_full()
                        .self_start()
                        .px(40.0)
                        .pt(46.0)
                        .pb(60.0)
                        .center_y()
                        .child(column),
                ),
        )
}

/// A card of rows, a thin line between each two.
pub fn card(p: &Pal, key: &str, rows: Vec<El>) -> El {
    let mut card = col()
        .key(format!("card-{key}"))
        .w_full()
        .radius(14.0)
        .fill(p.layer1)
        .border(1.0, p.border)
        .clip_rounded(14.0);
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            card = card.child(el().w_full().h(1.0).fill(p.border_muted));
        }
        card = card.child(r);
    }
    card
}

/// A titled card of rows.
pub fn section(p: &Pal, key: &str, title: &str, rows: Vec<El>) -> El {
    col()
        .key(format!("section-{key}"))
        .w_full()
        .gap(11.0)
        .child(
            text(title.to_owned())
                .font(style(14.0, 600.0))
                .color(p.text),
        )
        .child(card(p, key, rows))
}

/// One setting: its name and a line about it on the left, its control on the right.
pub fn line(p: &Pal, key: &str, label: &str, about: Option<&str>, control: El) -> El {
    marked_line(p, key, None, label, about, control)
}

/// A line led by a mark, such as a service's logo.
pub fn marked_line(
    p: &Pal,
    key: &str,
    mark: Option<El>,
    label: &str,
    about: Option<&str>,
    control: El,
) -> El {
    let mut words = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(label.to_owned())
            .font(style(14.0, 500.0))
            .color(p.text),
    );
    if let Some(about) = about {
        words = words.child(
            text(about.to_owned())
                .font(style(13.0, 400.0).lh(19.0))
                .color(p.faint)
                // A path has no spaces to break at; it breaks anywhere rather than run under the control.
                .wrap_anywhere()
                .w_full(),
        );
    }
    let mut line = row()
        .key(format!("row-{key}"))
        .w_full()
        .px(18.0)
        .py(14.0)
        .gap(20.0)
        .center_y();
    if let Some(mark) = mark {
        // The mark sits closer to its words than the control does.
        line = line.child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(14.0)
                .center_y()
                .child(mark)
                .child(words),
        );
    } else {
        line = line.child(words);
    }
    line.child(control)
}

/// An on/off switch for a row.
pub fn toggle(
    p: &Pal,
    key: &str,
    on: bool,
    enabled: bool,
    flip: impl Fn(&mut Host, &mut Tx) + 'static,
) -> El {
    let switch = Switch::new(on)
        .hide_label()
        .label(key.to_owned())
        .control_size(rune_kit::ControlSize::Regular);
    let switch = if enabled {
        switch.on_toggle_tx(flip)
    } else {
        switch.disabled(true)
    };
    switch.build(kit(p)).key(format!("toggle-{key}"))
}

/// A bordered button.
pub fn button(p: &Pal, key: &str, label: &str) -> El {
    row()
        .key(key.to_owned())
        .h(30.0)
        .px(13.0)
        .radius(9.0)
        .center()
        .border(1.0, p.border)
        .fill(p.bg_base)
        .hover(p.hover)
        .child(
            text(label.to_owned())
                .font(style(13.0, 400.0))
                .color(p.text),
        )
}

/// A button that shows the current choice and opens the list of the others.
pub fn choice(p: &Pal, key: &str, label: &str) -> El {
    row()
        .key(key.to_owned())
        .h(30.0)
        .pl(12.0)
        .pr(9.0)
        .gap(8.0)
        .radius(9.0)
        .center_y()
        .border(1.0, p.border)
        .fill(p.bg_base)
        .hover(p.hover)
        .child(
            text(label.to_owned())
                .font(style(13.0, 400.0))
                .color(p.text)
                .truncate()
                .max_w(260.0),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(p.faint))
}

/// A value shown as it is, for what cannot be changed here.
pub fn value(p: &Pal, text_: impl Into<String>) -> El {
    text(text_.into())
        .font(style(13.0, 400.0))
        .color(p.muted)
        .truncate()
        .max_w(320.0)
}

/// A line of text under a card or in place of one.
pub fn note(p: &Pal, text_: impl Into<String>) -> El {
    text(text_.into())
        .font(style(13.0, 400.0).lh(19.0))
        .color(p.faint)
        .wrap()
        .w_full()
}
