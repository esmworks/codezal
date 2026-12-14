//! The panel on the right of the chat: tabs that show what the agent is working on (the folder's changes and
//! files, its background work, a terminal, a browser). ⌘G opens and closes it, its left edge sets its width, and
//! the tabs open from its "+" menu or, while none is open, from the tiles that fill it.

pub mod background;
pub mod browser;
pub mod changes;
pub mod files;
mod git;
pub mod shell;
pub mod terminal;
pub mod turn_file;
pub mod work;

use rune::{El, Icon, TextStyle, Tx, Waker, col, el, icon, row, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::{icons, words};

/// The width the panel opens at, and its narrowest.
pub const WIDTH: f32 = 372.0;
const MIN_W: f32 = 200.0;
/// What the chat keeps beside a widened panel.
const CHAT_MIN: f32 = 520.0;
const HEAD_H: f32 = crate::sidebar::BAR_H;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Changes,
    Files,
    Background,
    Browser,
    /// A terminal by its number; 0 asks for a new one.
    Terminal(u32),
    /// A file a turn changed, opened from the list under the turn; the "+" menu does not offer it.
    TurnFile,
}

impl Tab {
    /// The tabs in the order the "+" menu offers them.
    const ALL: [Tab; 5] = [
        Tab::Browser,
        Tab::Terminal(0),
        Tab::Files,
        Tab::Changes,
        Tab::Background,
    ];

    fn label(self) -> String {
        match self {
            Tab::Changes => words::tab_changes().to_owned(),
            Tab::Files => words::tab_files().to_owned(),
            Tab::Background => words::tab_background().to_owned(),
            Tab::Browser => words::tab_browser().to_owned(),
            Tab::Terminal(0) => words::tab_terminal().to_owned(),
            Tab::Terminal(n) => words::terminal(n),
            Tab::TurnFile => words::tab_changes().to_owned(),
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Tab::Changes => &icons::CHANGES,
            Tab::Files => &icons::FILE,
            Tab::Background => &icons::LIST,
            Tab::Browser => &icons::GLOBE,
            Tab::Terminal(_) => &icons::TERMINAL,
            Tab::TurnFile => &icons::FILE,
        }
    }

    fn key(self) -> String {
        match self {
            Tab::Changes => "changes".into(),
            Tab::Files => "files".into(),
            Tab::Background => "background".into(),
            Tab::Browser => "browser".into(),
            Tab::Terminal(0) => "terminal".into(),
            Tab::Terminal(n) => format!("terminal-{n}"),
            Tab::TurnFile => "turn-file".into(),
        }
    }
}

pub struct Panel {
    pub open: bool,
    pub width: f32,
    /// The panel takes the chat's place.
    pub full: bool,
    pub tabs: Vec<Tab>,
    pub active: Option<Tab>,
    /// The "+" menu is showing.
    pub menu: bool,
    pub changes: changes::Changes,
    pub files: files::Files,
    pub background: background::Background,
    pub browser: browser::Browser,
    pub turn_file: turn_file::TurnFile,
    pub terms: Vec<terminal::Term>,
    /// The number the next terminal takes.
    next_term: u32,
}

impl Default for Panel {
    fn default() -> Self {
        Panel {
            open: false,
            width: WIDTH,
            full: false,
            tabs: Vec::new(),
            active: None,
            menu: false,
            changes: changes::Changes::default(),
            files: files::Files::default(),
            background: background::Background::default(),
            browser: browser::Browser::default(),
            turn_file: turn_file::TurnFile::default(),
            terms: Vec::new(),
            next_term: 1,
        }
    }
}

impl Panel {
    /// Brings `tab` to the front, opening it (and the panel) when needed.
    pub fn show(&mut self, tab: Tab, cwd: &str, wake: Option<&Waker>) {
        self.open = true;
        self.menu = false;
        let tab = match tab {
            Tab::Terminal(0) => {
                let id = self.next_term;
                self.next_term += 1;
                self.terms.push(terminal::Term::start(
                    id,
                    cwd,
                    terminal::view::FIRST_SIZE,
                    wake,
                ));
                Tab::Terminal(id)
            }
            t => t,
        };
        if !self.tabs.contains(&tab) {
            self.tabs.push(tab);
        }
        self.active = Some(tab);
        self.load(tab, cwd, wake);
    }

    /// Reads what `tab` shows anew: on opening it, and when the folder changes under it.
    fn load(&mut self, tab: Tab, cwd: &str, wake: Option<&Waker>) {
        match tab {
            Tab::Changes => self.changes.refresh(cwd, wake),
            Tab::Files => self.files.refresh(cwd, wake),
            // The tab's own tick asks the agent; a load only makes it ask now.
            Tab::Background => self.background.ask_now(),
            // A terminal keeps the folder it started in, and its shell; a page stays on the page; a turn's file
            // is the turn's diff, which the folder changing does not change.
            Tab::Terminal(_) | Tab::Browser | Tab::TurnFile => {}
        }
    }

    pub fn close_tab(&mut self, tab: Tab) {
        let Some(i) = self.tabs.iter().position(|t| *t == tab) else {
            return;
        };
        self.tabs.remove(i);
        if let Tab::Terminal(id) = tab {
            // Its shell, and what runs in it, ends with the tab.
            self.terms.retain(|t| t.id != id);
        }
        if tab == Tab::Browser {
            // Its page goes out of the window with it.
            self.browser = browser::Browser::default();
        }
        if self.active == Some(tab) {
            self.active = self
                .tabs
                .get(i.saturating_sub(1))
                .or(self.tabs.first())
                .copied();
        }
    }

    /// The folder's changes may have moved: after the agent's turn, or when asked.
    pub fn stale(&mut self, cwd: &str, wake: Option<&Waker>) {
        if !self.open {
            // The card beside the chat counts the changes while the panel is closed.
            self.changes.refresh(cwd, wake);
            return;
        }
        for tab in self.tabs.clone() {
            self.load(tab, cwd, wake);
        }
    }

    /// Takes in what the panel's threads found, and follows the window to another folder; true when anything
    /// changed.
    pub fn poll(&mut self, cwd: &str, wake: Option<&Waker>) -> bool {
        let mut changed = self.changes.poll(wake) | self.files.poll();
        for t in &self.terms {
            if let Ok(sh) = &t.shell {
                changed |= sh.take_dirty();
            }
        }
        if self.open
            && let Some(tab) = self.active
        {
            let shown = match tab {
                Tab::Changes => self.changes.cwd.as_deref(),
                Tab::Files => self.files.cwd.as_deref(),
                Tab::Background | Tab::Terminal(_) | Tab::Browser | Tab::TurnFile => Some(cwd),
            };
            if shown != Some(cwd) {
                self.load(tab, cwd, wake);
                changed = true;
            }
        }
        changed
    }
}

/// A terminal brought to the front takes the keyboard.
pub fn focus_terminal(s: &Host, tx: &mut Tx) {
    if s.panel.open
        && let Some(Tab::Terminal(id)) = s.panel.active
    {
        tx.focus(format!("term-{id}"), false);
    }
}

/// ⌘J: a terminal to type into: the open one, the last one, or a new one; again on a shown terminal, the panel
/// closes.
pub fn toggle_terminal(s: &mut Host, tx: &mut Tx) {
    let p = &mut s.panel;
    if p.open && matches!(p.active, Some(Tab::Terminal(_))) {
        p.open = false;
        p.full = false;
        return;
    }
    let tab = p
        .terms
        .last()
        .map_or(Tab::Terminal(0), |t| Tab::Terminal(t.id));
    let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
    s.panel.show(tab, &cwd, wake.as_ref());
    focus_terminal(s, tx);
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

fn icon_button(p: &Pal, key: impl Into<String>, glyph: &'static Icon, label: &str) -> El {
    el().key(key)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover(p.hover)
        .label(label)
        .child(icon(glyph, 14.0).color(p.muted))
}

fn tab_chip(p: &Pal, tab: Tab, label: String, active: bool, badge: usize) -> El {
    let mut chip = row()
        .key(format!("tab-{}", tab.key()))
        .h(28.0)
        .pl(10.0)
        .pr(4.0)
        .gap(6.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .child(icon(tab.icon(), 13.0).color(if active { p.text } else { p.muted }))
        .child(
            text(label.clone())
                .font(style(12.5, if active { 500.0 } else { 400.0 }))
                .color(if active { p.text } else { p.muted })
                .truncate(),
        );
    if badge > 0 {
        chip = chip.child(
            el().h(16.0)
                .min_w(16.0)
                .px(5.0)
                .radius(8.0)
                .center()
                .fill(p.layer3)
                .child(
                    text(badge.to_string())
                        .font(style(10.5, 600.0))
                        .color(p.text),
                ),
        );
    }
    chip = chip
        .child(
            icon_button(
                p,
                format!("close-{}", tab.key()),
                &icons::X,
                &words::close_tab(&label),
            )
            .size(20.0, 20.0)
            .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                s.panel.close_tab(tab);
                tx.instant();
            }),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
            s.panel.show(tab, &cwd, wake.as_ref());
            focus_terminal(s, tx);
            tx.instant();
        });
    if active {
        chip = chip.fill(p.layer1).shadow(1.0, 2.0, p.shadow);
    }
    chip
}

fn head(s: &Host, p: &Pal) -> El {
    let mut tabs = row()
        .key("panel-tabs")
        .gap(4.0)
        .grow(1.0)
        .min_w(0.0)
        .center_y();
    for &tab in &s.panel.tabs {
        let badge = if tab == Tab::Background {
            s.panel.background.busy()
        } else {
            0
        };
        // A turn's file is named by the file it shows.
        let label = match tab {
            Tab::TurnFile => s.panel.turn_file.name().to_owned(),
            t => t.label(),
        };
        tabs = tabs.child(tab_chip(p, tab, label, s.panel.active == Some(tab), badge));
    }
    tabs = tabs.child(
        icon_button(p, "panel-new-tab", &icons::PLUS, words::new_tab()).on_press_tx(
            |s: &mut Host, tx: &mut Tx| {
                s.panel.menu = !s.panel.menu;
                tx.instant();
            },
        ),
    );
    let (full_icon, full_label) = if s.panel.full {
        (&icons::COLLAPSE, words::shrink())
    } else {
        (&icons::EXPAND, words::full_screen())
    };
    row()
        .key("panel-head")
        .w_full()
        .h(HEAD_H)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .child(tabs)
        .child(
            icon_button(p, "panel-full", full_icon, full_label).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.panel.full = !s.panel.full;
                    tx.instant();
                },
            ),
        )
        .child(
            icon_button(p, "panel-close", &icons::X, words::close_panel()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.panel.open = false;
                    s.panel.full = false;
                    tx.instant();
                },
            ),
        )
}

/// The "+" menu: every tab, with a mark on those already open.
fn menu(s: &Host, p: &Pal) -> El {
    let mut list = col()
        .key("panel-menu")
        .w(210.0)
        .py(4.0)
        .radius(10.0)
        .fill(p.layer1)
        .border(1.0, p.border)
        .shadow(4.0, 16.0, p.shadow);
    for tab in Tab::ALL {
        let open = s.panel.tabs.contains(&tab) && tab != Tab::Terminal(0);
        let mut item = row()
            .key(format!("menu-{}", tab.key()))
            .w_full()
            .h(30.0)
            .px(10.0)
            .gap(9.0)
            .center_y()
            .hover(p.hover)
            .child(icon(tab.icon(), 14.0).color(p.muted))
            .child(
                text(tab.label())
                    .font(style(13.0, 400.0))
                    .color(p.text)
                    .grow(1.0),
            );
        if open {
            item = item.child(icon(&icons::CHECK, 13.0).color(p.muted));
        }
        list = list.child(item.on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
            s.panel.show(tab, &cwd, wake.as_ref());
            focus_terminal(s, tx);
            tx.instant();
        }));
    }
    list
}

const TILE_W: f32 = 118.0;
const TILE_GAP: f32 = 10.0;
const TILES_PAD: f32 = 16.0;

/// How many tiles fit side by side in a panel `width` points wide; never fewer than one.
fn tile_columns(width: f32) -> usize {
    let room = width - 2.0 * TILES_PAD + TILE_GAP;
    ((room / (TILE_W + TILE_GAP)).floor() as usize).clamp(1, Tab::ALL.len())
}

/// With no tab open, the panel offers them as tiles, in as many columns as its width holds.
fn tiles(p: &Pal, width: f32) -> El {
    let mut grid = col().key("panel-tiles").gap(TILE_GAP).center_y();
    for line in Tab::ALL.chunks(tile_columns(width)) {
        let mut row_el = row().gap(TILE_GAP);
        for &tab in line {
            row_el = row_el.child(
                col()
                    .key(format!("tile-{}", tab.key()))
                    .size(TILE_W, 104.0)
                    .gap(10.0)
                    .radius(12.0)
                    .center()
                    .fill(p.layer1)
                    .border(1.0, p.border_muted)
                    .hover(p.hover)
                    .child(icon(tab.icon(), 20.0).color(p.muted))
                    .child(text(tab.label()).font(style(13.0, 400.0)).color(p.text))
                    .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                        let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
                        s.panel.show(tab, &cwd, wake.as_ref());
                        focus_terminal(s, tx);
                        tx.instant();
                    }),
            );
        }
        grid = grid.child(row_el);
    }
    el().key("panel-empty")
        .w_full()
        .grow(1.0)
        .center()
        .px(TILES_PAD)
        .child(grid)
}

/// The panel's left edge, dragged to widen or narrow it; a double press gives it its first width back.
fn edge() -> El {
    el().key("panel-edge")
        .pin(Some(0.0), Some(0.0), None, Some(0.0))
        .w(6.0)
        .cursor(rune::Cursor::ResizeColumn)
        .on_drag(|s: &mut Host, d: &mut rune::Drag, tx: &mut Tx| {
            tx.instant();
            match d.phase {
                rune::Phase::Down => d.data = s.panel.width,
                // Dragging left widens the panel.
                rune::Phase::Move => s.panel.width = (d.data - d.dx).max(MIN_W).round(),
                rune::Phase::Up if d.cancelled() => s.panel.width = d.data,
                rune::Phase::Up => {}
            }
        })
        .on_double_press_tx(|s: &mut Host, tx: &mut Tx| {
            s.panel.width = WIDTH;
            tx.instant();
        })
}

/// The width the panel draws at in a window `room` points wide (beside the sidebar): its own, but never so wide
/// the chat loses its room.
pub fn width(s: &Host, room: f32) -> f32 {
    s.panel.width.clamp(MIN_W, (room - CHAT_MIN).max(260.0))
}

pub fn view(s: &Host, p: &Pal, width: f32) -> El {
    let body = match s.panel.active {
        None => tiles(p, width),
        Some(Tab::Changes) => changes::view(s, p),
        Some(Tab::Files) => files::view(s, p, width),
        Some(Tab::Background) => background::view(s, p),
        Some(Tab::Terminal(id)) => terminal::view::view(s, p, id),
        Some(Tab::Browser) => browser::view(s, p),
        Some(Tab::TurnFile) => turn_file::view(s, p),
    };
    let mut panel = col()
        .key("panel")
        .h_full()
        .fill(p.bg_base)
        .border_sides([0.0, 0.0, 0.0, 1.0], p.border_muted)
        // The line takes its own room, so a tab that fills its background (the diffs) does not paint over it.
        .border_layout()
        .child(head(s, p))
        .child(
            el().key("panel-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                // Nothing a tab draws reaches over the chat beside it.
                .clip_rounded(0.0)
                .child(body),
        );
    panel = if s.panel.full {
        panel.grow(1.0)
    } else {
        panel.w(width).child(edge())
    };
    if s.panel.menu {
        panel = panel.child(
            el().pin(None, Some(HEAD_H - 2.0), Some(8.0), None)
                .child(menu(s, p)),
        );
    }
    panel
}

/// The chat header's button that opens and closes the panel.
pub fn toggle(p: &Pal, open: bool) -> El {
    icon_button(p, "panel-toggle", &icons::PANEL, &words::panel_toggle())
        .fill(if open {
            p.layer2
        } else {
            rune::Color::TRANSPARENT
        })
        .on_press_tx(|s: &mut Host, tx: &mut Tx| {
            s.toggle_panel();
            tx.instant();
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fit_the_panel() {
        // At its narrowest the panel still shows one tile per line.
        assert_eq!(tile_columns(MIN_W), 1);
        assert_eq!(tile_columns(WIDTH), 2);
        // Wide enough, all five share a line, and never more.
        assert_eq!(tile_columns(700.0), 5);
        assert_eq!(tile_columns(4000.0), 5);
        for w in [MIN_W, WIDTH, 500.0, 700.0] {
            let n = tile_columns(w) as f32;
            assert!(
                n * TILE_W + (n - 1.0) * TILE_GAP + 2.0 * TILES_PAD
                    <= w.max(TILE_W + 2.0 * TILES_PAD)
            );
        }
    }
}
