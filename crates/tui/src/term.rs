//! What the terminal can show, and fitting each frame to it.
//!
//! The TUI is drawn with whatever colours read best, 24-bit ones included. A terminal that does not take 24-bit
//! colour shows them wrong or not at all (macOS Terminal, tmux without its `RGB` feature, the Linux console), so
//! each frame's colours are brought down to what the terminal says it takes before it is written; `NO_COLOR`
//! takes them away. Nothing that draws needs to know.
//!
//! Some things only the terminal can tell, so it is asked once at start ([`ask`]): its background colour, for
//! panels that suit a light or a dark one, and whether it speaks the kitty keyboard protocol, in which Shift+Enter
//! is told apart from Enter.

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

/// What the terminal answered at start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Answers {
    /// It speaks the kitty keyboard protocol.
    pub keyboard: bool,
    /// Its background colour.
    pub background: Option<(u8, u8, u8)>,
}

static ANSWERS: OnceLock<Answers> = OnceLock::new();

/// Text typed while the terminal was being asked, which the asking read with the answers.
static TYPED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// How long to wait for a terminal that answers nothing, not even the question every terminal answers. Only a Unix
/// terminal is asked, so this and the reading of its answers exist there, the reading in the tests everywhere too.
#[cfg(unix)]
const WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// Asks the terminal its background colour and whether it speaks the kitty keyboard protocol. Done once, as early
/// as the screen is ours and before anything else reads the keyboard, as the answers arrive with the keys; raw mode
/// is left on. The last question, the device attributes, is one every terminal answers, so the wait ends when its
/// answer comes rather than at a timeout. Text typed meanwhile is kept for [`typed_early`].
pub fn ask() -> Answers {
    *ANSWERS.get_or_init(|| {
        let (answers, typed) = ask_terminal();
        if let Ok(mut t) = TYPED.lock() {
            *t = typed;
        }
        answers
    })
}

/// Text typed while the terminal was being asked, once: keys other than text (arrows, Enter) are dropped.
pub fn typed_early() -> String {
    TYPED
        .lock()
        .map(|mut t| std::mem::take(&mut *t))
        .unwrap_or_default()
}

/// Whether the terminal's background is light, when it said what it is.
pub fn light_background() -> Option<bool> {
    let (r, g, b) = ANSWERS.get()?.background?;
    Some(0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32 > 128.0)
}

#[cfg(unix)]
fn ask_terminal() -> (Answers, String) {
    use std::io::{IsTerminal, Write};
    use std::os::fd::AsRawFd;
    let none = || (Answers::default(), String::new());
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return none();
    }
    if ratatui::crossterm::terminal::enable_raw_mode().is_err() {
        return none();
    }
    let mut out = std::io::stdout();
    if out
        .write_all(b"\x1b]11;?\x1b\\\x1b[?u\x1b[c")
        .and_then(|_| out.flush())
        .is_err()
    {
        return none();
    }
    let fd = std::io::stdin().as_raw_fd();
    let end = std::time::Instant::now() + WAIT;
    let mut got = Vec::new();
    loop {
        let p = parse_answers(&got);
        let left = end.saturating_duration_since(std::time::Instant::now());
        if p.done || left.is_zero() {
            return (p.answers, p.typed);
        }
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, and a buffer of the length given to read.
        let ready = unsafe { libc::poll(&mut pfd, 1, left.as_millis().max(1) as libc::c_int) };
        if ready <= 0 {
            continue;
        }
        let mut buf = [0u8; 256];
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            let p = parse_answers(&got);
            return (p.answers, p.typed);
        }
        let Some(chunk) = buf.get(..n as usize) else {
            let p = parse_answers(&got);
            return (p.answers, p.typed);
        };
        got.extend_from_slice(chunk);
    }
}

#[cfg(not(unix))]
fn ask_terminal() -> (Answers, String) {
    (Answers::default(), String::new())
}

/// What the terminal sent while being asked.
#[cfg(any(unix, test))]
#[derive(Debug, Default, PartialEq)]
struct Parsed {
    answers: Answers,
    /// Its answer to the device attributes, the last question, has come.
    done: bool,
    /// Text typed in between, without other keys.
    typed: String,
}

#[cfg(any(unix, test))]
fn parse_answers(b: &[u8]) -> Parsed {
    let mut p = Parsed::default();
    let mut plain = Vec::new();
    let mut i = 0;
    while let Some(&byte) = b.get(i) {
        if byte != 0x1b {
            plain.push(byte);
            i += 1;
            continue;
        }
        match b.get(i + 1) {
            Some(b'[') => {
                // CSI: parameters and intermediates, then a final byte. `?…u` is the keyboard protocol's flags
                // and `?…c` the device attributes; others are keys, dropped.
                let mut j = i + 2;
                while b.get(j).is_some_and(|c| !(0x40..=0x7e).contains(c)) {
                    j += 1;
                }
                let question = b.get(i + 2) == Some(&b'?');
                match b.get(j) {
                    Some(b'u') if question => p.answers.keyboard = true,
                    Some(b'c') if question => p.done = true,
                    _ => {}
                }
                i = j + 1;
            }
            Some(b']') => {
                // OSC 11 ; rgb:RRRR/GGGG/BBBB, ended by BEL or ST.
                let rest = b.get(i + 2..).unwrap_or_default();
                let end = rest
                    .iter()
                    .position(|&c| c == 0x07 || c == 0x1b)
                    .unwrap_or(rest.len());
                if let Some(color) = std::str::from_utf8(rest.get(..end).unwrap_or_default())
                    .ok()
                    .and_then(|s| s.strip_prefix("11;"))
                    .and_then(parse_rgb)
                {
                    p.answers.background = Some(color);
                }
                let st = rest.get(end) == Some(&0x1b);
                i += 2 + end + if st { 2 } else { 1 };
            }
            // Alt and a key, or Esc alone.
            _ => i += 2,
        }
    }
    p.typed = String::from_utf8_lossy(&plain)
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    p
}

/// `rgb:R/G/B` with one to four hex digits a component, as X11 writes colours.
#[cfg(any(unix, test))]
fn parse_rgb(s: &str) -> Option<(u8, u8, u8)> {
    let mut parts = s.strip_prefix("rgb:")?.split('/').map(|p| {
        let v = u32::from_str_radix(p, 16).ok()?;
        let max = 16u32.checked_pow(p.len() as u32)? - 1;
        (p.len() <= 4 && max > 0).then(|| (v * 255 / max) as u8)
    });
    let rgb = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(rgb)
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
    // Below 232 the entry is under 216, so each of the three digits is under 6 and the lookup always hits.
    let level = |digit: u8| CUBE.get(digit as usize).copied().unwrap_or_default();
    (level(i / 36), level(i / 6 % 6), level(i % 6))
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
    fn the_terminals_answers_are_read() {
        let p = parse_answers(b"\x1b]11;rgb:ffff/ffff/f0f0\x1b\\\x1b[?1u\x1b[?62;22c");
        assert!(p.done);
        assert_eq!(
            p.answers,
            Answers {
                keyboard: true,
                background: Some((255, 255, 240)),
            }
        );
        assert_eq!(p.typed, "");
        // A terminal that knows neither question answers only the last one; one not done answering yet.
        assert_eq!(parse_answers(b"\x1b[?6c").answers, Answers::default());
        assert!(!parse_answers(b"\x1b]11;rgb:00/00/00\x07\x1b[?0u").done);
        assert_eq!(
            parse_answers(b"\x1b]11;rgb:1/2/3\x07").answers.background,
            Some((17, 34, 51))
        );
        assert_eq!(parse_rgb("rgb:12345/0/0"), None);
        assert_eq!(parse_rgb("rgb:ff/ff"), None);
    }

    #[test]
    fn text_typed_while_asking_is_kept_and_other_keys_dropped() {
        let p = parse_answers("hé\x1b[Al\x1b]11;rgb:0/0/0\x07lo\r\x1bx\x1b[?62c!".as_bytes());
        assert!(p.done);
        assert_eq!(p.typed, "héllo!");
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
