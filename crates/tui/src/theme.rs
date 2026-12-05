//! The colours the screen is drawn with, by what they mean rather than by where they are used, so that a theme
//! from the config file (`tui.theme`) changes them everywhere at once.

use std::sync::OnceLock;

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use serde_json::Value;

/// What each colour is for. `Color::Reset` means the terminal's own colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// Ordinary text; the terminal's own unless a theme sets one.
    pub text: Color,
    /// Text that matters less: hints, borders, thoughts, line numbers.
    pub dim: Color,
    /// Headings and group names.
    pub accent: Color,
    pub link: Color,
    /// Inline code, and code blocks in a language that is not coloured.
    pub code: Color,
    /// Finished calls and notes that something worked.
    pub success: Color,
    pub error: Color,
    /// Calls still running and notes that need a look.
    pub warning: Color,
    /// The background of your messages and of the selected row of a list.
    pub user: Color,
    /// The background of the command list.
    pub panel: Color,
    /// Lines a change adds and removes.
    pub added: Color,
    pub removed: Color,
    /// The background of text selected with the mouse; the terminal's reverse video when `Reset`.
    pub selection: Color,
    /// The frame around a permission request.
    pub permission: Color,
    /// The theme code blocks are coloured with, by its name among the bundled ones.
    pub code_theme: String,
}

/// The roles a theme's `colors` may set, by the name the config file uses.
pub const ROLES: &[&str] = &[
    "text",
    "dim",
    "accent",
    "link",
    "code",
    "success",
    "error",
    "warning",
    "user",
    "panel",
    "added",
    "removed",
    "selection",
    "permission",
];

impl Theme {
    /// For a dark terminal; the colours codezal always had there.
    pub fn dark() -> Theme {
        Theme {
            text: Color::Reset,
            dim: Color::DarkGray,
            accent: Color::Cyan,
            link: Color::Blue,
            code: Color::Yellow,
            success: Color::Green,
            error: Color::Red,
            warning: Color::Yellow,
            user: Color::Rgb(30, 41, 59),
            panel: Color::Rgb(44, 46, 54),
            added: Color::Green,
            removed: Color::Red,
            selection: Color::Reset,
            permission: Color::Yellow,
            code_theme: "base16-ocean.dark".into(),
        }
    }

    /// For a light terminal: light panels, and code coloured for a light background. The other colours are the
    /// terminal's own palette, which a light terminal theme already makes readable on its background.
    pub fn light() -> Theme {
        Theme {
            user: Color::Rgb(226, 232, 244),
            panel: Color::Rgb(232, 232, 236),
            code_theme: "InspiredGitHub".into(),
            ..Theme::dark()
        }
    }

    fn role(&mut self, name: &str) -> Option<&mut Color> {
        Some(match name {
            "text" => &mut self.text,
            "dim" => &mut self.dim,
            "accent" => &mut self.accent,
            "link" => &mut self.link,
            "code" => &mut self.code,
            "success" => &mut self.success,
            "error" => &mut self.error,
            "warning" => &mut self.warning,
            "user" => &mut self.user,
            "panel" => &mut self.panel,
            "added" => &mut self.added,
            "removed" => &mut self.removed,
            "selection" => &mut self.selection,
            "permission" => &mut self.permission,
            _ => return None,
        })
    }

    /// How text selected with the mouse is marked.
    pub fn selection_style(&self) -> Style {
        if self.selection == Color::Reset {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default().bg(self.selection)
        }
    }

    /// Gives text drawn without a colour of its own the theme's text colour. Done on the finished frame, so that
    /// every widget's plain text gets it without each one being told.
    pub fn paint_text(&self, buf: &mut Buffer) {
        if self.text == Color::Reset {
            return;
        }
        for cell in buf.content.iter_mut() {
            if cell.fg == Color::Reset {
                cell.fg = self.text;
            }
        }
    }

    /// The theme `tui.theme` describes: `"auto"`, `"dark"`, `"light"`, or an object with a `base` of those, the
    /// `colors` of some roles and a `code` theme. What cannot be read is said in `problems` and left as the base
    /// has it, so a mistake costs a colour rather than the start. `light` tells, when asked, whether the
    /// terminal's background is light.
    pub fn read(
        v: Option<&Value>,
        light: impl FnOnce() -> bool,
        problems: &mut Vec<String>,
    ) -> Theme {
        let mut base = "auto";
        let mut object = None;
        match v {
            None | Some(Value::Null) => {}
            Some(Value::String(name)) => base = name,
            Some(Value::Object(o)) => {
                object = Some(o);
                match o.get("base") {
                    None => {}
                    Some(Value::String(name)) => base = name,
                    Some(other) => problems.push(format!(
                        "`tui.theme.base` is {other}; use \"auto\", \"dark\" or \"light\""
                    )),
                }
            }
            Some(other) => problems.push(format!(
                "`tui.theme` is {other}; use \"auto\", \"dark\", \"light\" or an object"
            )),
        }
        let mut theme = match base {
            "dark" => Theme::dark(),
            "light" => Theme::light(),
            other => {
                if other != "auto" {
                    problems.push(format!(
                        "`tui.theme`: unknown theme `{other}`; use auto, dark or light"
                    ));
                }
                if light() {
                    Theme::light()
                } else {
                    Theme::dark()
                }
            }
        };
        let Some(o) = object else {
            return theme;
        };
        for key in o.keys() {
            if !matches!(key.as_str(), "base" | "colors" | "code") {
                problems.push(format!(
                    "`tui.theme`: unknown setting `{key}`; use base, colors or code"
                ));
            }
        }
        match o.get("colors") {
            None => {}
            Some(Value::Object(colors)) => {
                for (role, value) in colors {
                    let Some(slot) = theme.role(role) else {
                        problems.push(format!(
                            "`tui.theme.colors`: unknown colour `{role}`; use {}",
                            ROLES.join(", ")
                        ));
                        continue;
                    };
                    match value.as_str().and_then(parse_color) {
                        Some(c) => *slot = c,
                        None => problems.push(format!(
                            "`tui.theme.colors.{role}`: {value} is not a colour; write \"#rrggbb\", a name such as \"cyan\", or a palette number"
                        )),
                    }
                }
            }
            Some(other) => problems.push(format!(
                "`tui.theme.colors` is {other}; it is an object of colours by role"
            )),
        }
        match o.get("code") {
            None => {}
            Some(Value::String(name)) if crate::highlight::has_theme(name) => {
                theme.code_theme = name.clone();
            }
            Some(other) => problems.push(format!(
                "`tui.theme.code`: {other} is not a code theme; use one of {}",
                crate::highlight::theme_names().join(", ")
            )),
        }
        theme
    }
}

/// A colour as the config file writes it: `#rrggbb`, a name (`cyan`, `lightred`, `darkgray`, `default`) or a
/// number of the terminal's 256-colour palette.
pub fn parse_color(s: &str) -> Option<Color> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("default") {
        return Some(Color::Reset);
    }
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        return Some(Color::Rgb(byte(0)?, byte(2)?, byte(4)?));
    }
    s.parse().ok()
}

/// A style of that foreground colour.
pub fn fg(c: Color) -> Style {
    Style::default().fg(c)
}

static THEME: OnceLock<Theme> = OnceLock::new();

/// Sets the theme for the rest of the run. Done once, before the first frame; drawn lines are kept, so a theme
/// changed later would show only on what is drawn after.
pub fn install(theme: Theme) {
    let _ = THEME.set(theme);
}

/// The theme in use: the one installed, or else the one that suits the terminal's background.
pub fn current() -> &'static Theme {
    THEME.get_or_init(|| Theme::read(None, light_background, &mut Vec::new()))
}

/// Whether the terminal's background is light. The colour the terminal gave when asked comes first, as most
/// terminals do not set `COLORFGBG` (`fg;bg`, with 7 or 15 for a light background); without either, the
/// background is taken as dark, as most are.
pub fn light_background() -> bool {
    crate::term::light_background().unwrap_or_else(|| {
        std::env::var("COLORFGBG")
            .ok()
            .and_then(|v| v.rsplit(';').next().map(str::to_string))
            .is_some_and(|bg| bg == "7" || bg == "15")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(v: Value, light: bool) -> (Theme, Vec<String>) {
        let mut problems = Vec::new();
        let theme = Theme::read(Some(&v), || light, &mut problems);
        (theme, problems)
    }

    #[test]
    fn auto_follows_the_terminals_background() {
        assert_eq!(read(json!("auto"), true).0, Theme::light());
        assert_eq!(read(json!("auto"), false).0, Theme::dark());
        let mut problems = Vec::new();
        assert_eq!(Theme::read(None, || true, &mut problems), Theme::light());
        // A named theme does not depend on the terminal.
        assert_eq!(read(json!("dark"), true).0, Theme::dark());
        assert_eq!(read(json!("light"), false).0, Theme::light());
        assert!(problems.is_empty());
    }

    #[test]
    fn a_theme_object_changes_only_the_colours_it_names() {
        let (theme, problems) = read(
            json!({"base": "light", "colors": {"accent": "#88c0d0", "dim": "darkgray", "code": "208"},
                   "code": "Solarized (light)"}),
            false,
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.accent, Color::Rgb(0x88, 0xc0, 0xd0));
        assert_eq!(theme.dim, Color::DarkGray);
        assert_eq!(theme.code, Color::Indexed(208));
        assert_eq!(theme.code_theme, "Solarized (light)");
        assert_eq!(theme.user, Theme::light().user);
    }

    #[test]
    fn mistakes_are_said_and_cost_only_what_they_name() {
        let (theme, problems) = read(
            json!({"base": "dark", "colors": {"accent": "#zzz", "sparkle": "red", "error": "magenta"},
                   "code": "no such theme", "extra": 1}),
            true,
        );
        assert_eq!(theme.accent, Theme::dark().accent);
        assert_eq!(theme.error, Color::Magenta);
        assert_eq!(theme.code_theme, Theme::dark().code_theme);
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("`sparkle`")));
        assert!(problems
            .iter()
            .any(|p| p.contains("tui.theme.colors.accent")));
        assert!(problems.iter().any(|p| p.contains("InspiredGitHub")));
        assert!(problems.iter().all(|p| !p.contains('\n')));

        let (theme, problems) = read(json!("solarized"), false);
        assert_eq!(theme, Theme::dark());
        assert!(problems[0].contains("unknown theme `solarized`"));
        let (_, problems) = read(json!(3), false);
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn colours_are_read_in_the_forms_the_readme_gives() {
        assert_eq!(parse_color("#0A0b0C"), Some(Color::Rgb(10, 11, 12)));
        assert_eq!(parse_color("cyan"), Some(Color::Cyan));
        assert_eq!(parse_color("default"), Some(Color::Reset));
        assert_eq!(parse_color("42"), Some(Color::Indexed(42)));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("nope"), None);
    }

    #[test]
    fn a_text_colour_fills_only_cells_without_one() {
        let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 2, 1));
        buf[(1, 0)].fg = Color::Red;
        let theme = Theme {
            text: Color::Rgb(1, 2, 3),
            ..Theme::dark()
        };
        theme.paint_text(&mut buf);
        assert_eq!(buf[(0, 0)].fg, Color::Rgb(1, 2, 3));
        assert_eq!(buf[(1, 0)].fg, Color::Red);
    }
}
