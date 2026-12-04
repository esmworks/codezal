//! What the terminal can show, and fitting each frame to it.
//!
//! The TUI is drawn with whatever colours read best, 24-bit ones included. A terminal that does not take 24-bit
//! colour shows them wrong or not at all (macOS Terminal, tmux without its `RGB` feature, the Linux console), so
//! each frame's colours are brought down to what the terminal says it takes before it is written; `NO_COLOR`
//! takes them away. Nothing that draws needs to know.

use std::sync::OnceLock;

use ratatui::buffer::Buffer;
use ratatui::style::Color;

/// The colours a terminal takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// None: `NO_COLOR` is set, or the terminal is `dumb`.
    None,
    /// The 16 named colours.
    Basic,
    /// The 256 of xterm's palette.
    Indexed,
    /// Any 24-bit colour.
    Rgb,
}

/// What the terminal takes, from the variables terminals set: `COLORTERM` says 24-bit colour where it is known,
/// `TERM` says 256 colours, and `NO_COLOR` turns colour off.
pub fn depth() -> Depth {
    static D: OnceLock<Depth> = OnceLock::new();
    *D.get_or_init(|| depth_from(&|k| std::env::var(k).ok()))
}

pub fn depth_from(env: &dyn Fn(&str) -> Option<String>) -> Depth {
    let set = |k: &str| env(k).filter(|v| !v.is_empty());
    if set("NO_COLOR").is_some() {
        return Depth::None;
    }
    let term = set("TERM").unwrap_or_default();
    if term == "dumb" {
        return Depth::None;
    }
    let colorterm = set("COLORTERM").unwrap_or_default().to_ascii_lowercase();
    // Windows Terminal takes 24-bit colour and says so only with its own variable; so does the console of Windows
    // 10 and later, where TERM is not set at all.
    if colorterm == "truecolor"
        || colorterm == "24bit"
        || term.ends_with("-direct")
        || set("WT_SESSION").is_some()
        || (cfg!(windows) && term.is_empty())
    {
        return Depth::Rgb;
    }
    if term.contains("256") {
        return Depth::Indexed;
    }
    Depth::Basic
}

/// Brings every colour in `buf` down to what `depth` shows.
pub fn fit(buf: &mut Buffer, depth: Depth) {
    if depth == Depth::Rgb {
        return;
    }
    for cell in buf.content.iter_mut() {
        cell.fg = fit_color(cell.fg, depth);
        cell.bg = fit_color(cell.bg, depth);
        cell.underline_color = fit_color(cell.underline_color, depth);
    }
}

fn fit_color(c: Color, depth: Depth) -> Color {
    match (depth, c) {
        (Depth::Rgb, c) => c,
        (Depth::None, _) => Color::Reset,
        (Depth::Indexed, Color::Rgb(r, g, b)) => Color::Indexed(nearest_indexed(r, g, b)),
        (Depth::Basic, Color::Rgb(r, g, b)) => nearest_basic(r, g, b),
        (Depth::Basic, Color::Indexed(i)) if i >= 16 => {
            let (r, g, b) = indexed_rgb(i);
            nearest_basic(r, g, b)
        }
        (_, c) => c,
    }
}

fn distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2) as u32;
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
}

const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The colour of entry `i` (16 to 255) of xterm's palette: a 6×6×6 cube, then 24 greys.
fn indexed_rgb(i: u8) -> (u8, u8, u8) {
    if i >= 232 {
        let v = 8 + 10 * (i - 232);
        return (v, v, v);
    }
    let i = i.saturating_sub(16);
    (
        CUBE[(i / 36) as usize],
        CUBE[(i / 6 % 6) as usize],
        CUBE[(i % 6) as usize],
    )
}

/// The nearest of the palette's cube and greys. The greys are looked at too: the cube's nearest to a dark grey
/// with a little blue in it is a deep blue, where the grey is what the eye expects.
fn nearest_indexed(r: u8, g: u8, b: u8) -> u8 {
    (16..=255u8)
        .min_by_key(|&i| distance(indexed_rgb(i), (r, g, b)))
        .unwrap_or(16)
}

/// The nearest of the 16 named colours, by their usual xterm values.
fn nearest_basic(r: u8, g: u8, b: u8) -> Color {
    const NAMED: [(Color, (u8, u8, u8)); 16] = [
        (Color::Black, (0, 0, 0)),
        (Color::Red, (205, 0, 0)),
        (Color::Green, (0, 205, 0)),
        (Color::Yellow, (205, 205, 0)),
        (Color::Blue, (0, 0, 238)),
        (Color::Magenta, (205, 0, 205)),
        (Color::Cyan, (0, 205, 205)),
        (Color::Gray, (229, 229, 229)),
        (Color::DarkGray, (127, 127, 127)),
        (Color::LightRed, (255, 0, 0)),
        (Color::LightGreen, (0, 255, 0)),
        (Color::LightYellow, (255, 255, 0)),
        (Color::LightBlue, (92, 92, 255)),
        (Color::LightMagenta, (255, 0, 255)),
        (Color::LightCyan, (0, 255, 255)),
        (Color::White, (255, 255, 255)),
    ];
    NAMED
        .iter()
        .min_by_key(|(_, rgb)| distance(*rgb, (r, g, b)))
        .map_or(Color::Reset, |(c, _)| *c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    fn depth_with(vars: &[(&str, &str)]) -> Depth {
        depth_from(&|k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn the_terminal_says_what_it_takes() {
        let full = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")];
        assert_eq!(depth_with(&full), Depth::Rgb);
        assert_eq!(
            depth_with(&[("TERM", "xterm-kitty"), ("COLORTERM", "24bit")]),
            Depth::Rgb
        );
        // macOS Terminal and tmux say 256 colours and nothing more.
        assert_eq!(depth_with(&[("TERM", "xterm-256color")]), Depth::Indexed);
        assert_eq!(depth_with(&[("TERM", "tmux-256color")]), Depth::Indexed);
        assert_eq!(depth_with(&[("TERM", "screen")]), Depth::Basic);
        assert_eq!(depth_with(&[("TERM", "linux")]), Depth::Basic);
        assert_eq!(depth_with(&[("TERM", "dumb")]), Depth::None);
        assert_eq!(
            depth_with(&[("TERM", "xterm-256color"), ("WT_SESSION", "x")]),
            Depth::Rgb
        );
        // NO_COLOR wins over everything; set empty it means nothing.
        assert_eq!(
            depth_with(&[full[0], full[1], ("NO_COLOR", "1")]),
            Depth::None
        );
        assert_eq!(
            depth_with(&[full[0], full[1], ("NO_COLOR", "")]),
            Depth::Rgb
        );
    }

    #[test]
    fn a_dark_grey_panel_stays_grey_in_256_colours() {
        let i = nearest_indexed(30, 41, 59);
        assert!(i >= 232, "{i} is not a grey");
        assert_eq!(nearest_indexed(255, 0, 0), 196);
        assert_eq!(indexed_rgb(196), (255, 0, 0));
        assert_eq!(indexed_rgb(232), (8, 8, 8));
    }

    #[test]
    fn a_frame_is_brought_down_to_the_terminals_colours() {
        let area = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(area);
        buf.set_style(
            area,
            Style::default()
                .fg(Color::Rgb(250, 0, 0))
                .bg(Color::Indexed(236)),
        );
        let mut b = buf.clone();
        fit(&mut b, Depth::Indexed);
        assert_eq!(
            (b.content[0].fg, b.content[0].bg),
            (Color::Indexed(196), Color::Indexed(236))
        );
        let mut b = buf.clone();
        fit(&mut b, Depth::Basic);
        assert_eq!(
            (b.content[0].fg, b.content[0].bg),
            (Color::LightRed, Color::Black)
        );
        let mut b = buf.clone();
        fit(&mut b, Depth::None);
        assert_eq!(
            (b.content[1].fg, b.content[1].bg),
            (Color::Reset, Color::Reset)
        );
        let mut b = buf.clone();
        fit(&mut b, Depth::Rgb);
        assert_eq!(b, buf);
    }
}
