//! A terminal drawn from its screen: one line of mono text per row, coloured by runs, with the cursor as an
//! inverted cell. The grid is fitted to the room the tab has.

use rune::{Color, El, Span, TextStyle, Tx, col, el, row, text};
use session_view::palette::Pal;

use super::{Term, keys};
use crate::host::Host;
use crate::words;

const SIZE: f32 = 12.0;
/// IBM Plex Mono's advance is 600 units of its 1000-unit em.
const CELL_W: f32 = SIZE * 0.6;
const CELL_H: f32 = 16.0;
const PAD: f32 = 10.0;
/// The size a shell starts at, before its tab has been laid out.
pub const FIRST_SIZE: (u16, u16) = (24, 80);

/// The rows and columns that fit `w` by `h` points.
pub fn fit(w: f32, h: f32) -> (u16, u16) {
    let cols = ((w - 2.0 * PAD) / CELL_W).floor().max(2.0) as u16;
    let rows = ((h - 2.0 * PAD) / CELL_H).floor().max(1.0) as u16;
    (rows, cols)
}

/// The sixteen colours programs name, tuned to read on the panel's background.
fn ansi(i: u8, dark: bool) -> Color {
    const DARK: [&str; 16] = [
        "#3b3b3b", "#f0645a", "#5fc97a", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#d0d0d0",
        "#6b6b6b", "#ff7b72", "#7ee787", "#f2cc60", "#79c0ff", "#d2a8ff", "#76e3ea", "#ffffff",
    ];
    const LIGHT: [&str; 16] = [
        "#24292f", "#cf222e", "#1a7f37", "#9a6700", "#0969da", "#8250df", "#1b7c83", "#6e7781",
        "#57606a", "#a40e26", "#2da44e", "#bf8700", "#218bff", "#a475f9", "#3192aa", "#8c959f",
    ];
    let table = if dark { DARK } else { LIGHT };
    table
        .get(i as usize & 15)
        .copied()
        .and_then(rune::color::hex)
        .unwrap_or(Color::BLACK)
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    rune::color::hex(&format!("#{r:02x}{g:02x}{b:02x}")).unwrap_or(Color::BLACK)
}

/// A colour of the 256 the terminal knows: the sixteen, a 6×6×6 cube, and a grey ramp.
fn indexed(i: u8, dark: bool) -> Color {
    match i {
        0..16 => ansi(i, dark),
        16..232 => {
            let n = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            rgb(v, v, v)
        }
    }
}

fn color(c: vt100::Color, dark: bool) -> Option<Color> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(indexed(i, dark)),
        vt100::Color::Rgb(r, g, b) => Some(rgb(r, g, b)),
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Look {
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
    italic: bool,
    underline: bool,
}

/// One row of the screen as its text and the runs that colour it.
fn line(
    screen: &vt100::Screen,
    r: u16,
    cols: u16,
    cursor: Option<u16>,
    p: &Pal,
) -> (String, Vec<Span>) {
    let mut s = String::new();
    let mut runs: Vec<(usize, usize, Look)> = Vec::new();
    for c in 0..cols {
        let Some(cell) = screen.cell(r, c) else { break };
        if cell.is_wide_continuation() {
            continue;
        }
        let start = s.len();
        let content = cell.contents();
        s.push_str(if content.is_empty() { " " } else { content });
        let (mut fg, mut bg) = (color(cell.fgcolor(), p.dark), color(cell.bgcolor(), p.dark));
        if cell.inverse() {
            (fg, bg) = (Some(bg.unwrap_or(p.bg_deep)), Some(fg.unwrap_or(p.text)));
        }
        if cursor == Some(c) {
            (fg, bg) = (Some(p.bg_deep), Some(p.text.alpha(0.85)));
        }
        if cell.dim() {
            fg = Some(fg.unwrap_or(p.text).alpha(0.6));
        }
        let look = Look {
            fg,
            bg,
            bold: cell.bold(),
            italic: cell.italic(),
            underline: cell.underline(),
        };
        match runs.last_mut() {
            Some((_, end, l)) if *l == look => *end = s.len(),
            _ => runs.push((start, s.len(), look)),
        }
    }
    let spans = runs
        .into_iter()
        .filter(|(_, _, l)| {
            *l != Look {
                fg: None,
                bg: None,
                bold: false,
                italic: false,
                underline: false,
            }
        })
        .map(|(a, b, l)| {
            let mut span = Span::new(a, b);
            if let Some(fg) = l.fg {
                span = span.color(fg);
            }
            if let Some(bg) = l.bg {
                span = span.bg(bg, 0.0);
            }
            if l.bold {
                span = span.bold();
            }
            if l.italic {
                span = span.italic();
            }
            if l.underline {
                span = span.underline(l.fg.unwrap_or(p.text));
            }
            span
        })
        .collect();
    (s, spans)
}

fn grid(t: &Term, p: &Pal) -> El {
    let font = TextStyle::new(SIZE, 400.0).mono().lh(CELL_H);
    let mut rows = col().key("grid").w_full().selection_group(true);
    match &t.shell {
        Ok(sh) => {
            let Ok(parser) = sh.screen.lock() else {
                return rows;
            };
            let screen = parser.screen();
            let (n, cols) = screen.size();
            let (n, cols) = (n.get(), cols.get());
            let (cr, cc) = screen.cursor_position();
            let shows_cursor = !screen.hide_cursor() && screen.scrollback() == 0 && !sh.exited();
            for r in 0..n {
                let cursor = (shows_cursor && r == cr).then_some(cc);
                let (s, spans) = line(screen, r, cols, cursor, p);
                rows = rows.child(
                    text(s)
                        .font(font)
                        .color(p.text)
                        .spans(spans)
                        .nowrap()
                        .selectable(true)
                        .h(CELL_H),
                );
            }
            if sh.exited() {
                rows = rows.child(
                    text(words::shell_exited().to_owned())
                        .font(TextStyle::new(12.0, 400.0))
                        .color(p.faint)
                        .mt(8.0),
                );
            }
        }
        Err(why) => {
            rows = rows.child(
                text(format!("{}: {why}", words::shell_failed()))
                    .font(TextStyle::new(12.0, 400.0))
                    .color(p.danger),
            );
        }
    }
    rows
}

fn bar_button(p: &Pal, key: String, label: &str) -> El {
    row()
        .key(key)
        .h(24.0)
        .px(8.0)
        .radius(6.0)
        .center_y()
        .hover(p.hover)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(12.0, 400.0))
                .color(p.muted),
        )
}

fn find(s: &mut Host, id: u32) -> Option<&mut Term> {
    s.panel.terms.iter_mut().find(|t| t.id == id)
}

pub fn view(s: &Host, p: &Pal, id: u32) -> El {
    let Some(t) = s.panel.terms.iter().find(|t| t.id == id) else {
        return el();
    };
    let bar = row()
        .key("term-bar")
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .child(
            text(crate::sidebar::folder_name(&t.cwd))
                .font(TextStyle::new(12.0, 500.0))
                .color(p.muted)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            bar_button(p, format!("term-clear-{id}"), words::clear()).on_press_tx(
                move |s: &mut Host, tx: &mut Tx| {
                    if let Some(Ok(sh)) = find(s, id).map(|t| &mut t.shell) {
                        sh.clear();
                    }
                    tx.focus(format!("term-{id}"), false);
                    tx.instant();
                },
            ),
        )
        .child(
            bar_button(p, format!("term-restart-{id}"), words::restart()).on_press_tx(
                move |s: &mut Host, tx: &mut Tx| {
                    let wake = s.waker.clone();
                    if let Some(t) = find(s, id) {
                        t.restart(wake.as_ref());
                    }
                    tx.focus(format!("term-{id}"), false);
                    tx.instant();
                },
            ),
        );
    let body = el()
        .key(format!("term-{id}"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(PAD)
        .fill(p.bg_deep)
        .focusable(true)
        .no_focus_ring()
        .role("terminal")
        .label(words::terminal(id))
        .child(grid(t, p))
        .on_layout(move |s: &mut Host, r: [f32; 4]| {
            let (rows, cols) = fit(r[2], r[3]);
            if let Some(Ok(sh)) = find(s, id).map(|t| &mut t.shell) {
                sh.resize(rows, cols);
            }
        })
        .on_focus_change(move |s: &mut Host, on: bool, _tx: &mut Tx| {
            if let Some(t) = find(s, id) {
                t.focused = on;
            }
        })
        .on_key(move |s: &mut Host, ev: &rune::KeyEvent, tx: &mut Tx| {
            let Some(t) = find(s, id) else { return false };
            let app_cursor = t
                .shell
                .as_ref()
                .ok()
                .and_then(|sh| {
                    sh.screen
                        .lock()
                        .ok()
                        .map(|p| p.screen().application_cursor())
                })
                .unwrap_or(false);
            match keys::bytes(ev, app_cursor) {
                Some(b) => {
                    if let Ok(sh) = &t.shell
                        && sh.exited()
                    {
                        // A key after the shell ended starts a new one.
                        let wake = s.waker.clone();
                        if let Some(t) = find(s, id) {
                            t.restart(wake.as_ref());
                        }
                    } else {
                        t.write(&b);
                    }
                    tx.instant();
                    true
                }
                None => false,
            }
        });
    col()
        .key(format!("terminal-{id}"))
        .w_full()
        .h_full()
        .child(bar)
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_fits_the_room() {
        assert_eq!(
            fit(2.0 * PAD + 80.0 * CELL_W, 2.0 * PAD + 24.0 * CELL_H),
            (24, 80)
        );
        // Never fewer than one row and two columns, however small the tab.
        assert_eq!(fit(0.0, 0.0), (1, 2));
    }

    #[test]
    fn the_colour_cube_and_grey_ramp_are_where_xterm_puts_them() {
        assert_eq!(indexed(16, true), rgb(0, 0, 0));
        assert_eq!(indexed(231, true), rgb(255, 255, 255));
        assert_eq!(indexed(232, true), rgb(8, 8, 8));
        assert_eq!(indexed(255, true), rgb(238, 238, 238));
    }
}
