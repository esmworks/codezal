//! Colours for the code blocks of answers, by the language their fence names. The grammars and themes come
//! bundled and are read once, on a thread of their own while the UI starts ([`warm`]), as reading them takes a
//! moment a frame should not wait for.

use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

fn syntaxes() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn themes() -> &'static ThemeSet {
    static T: OnceLock<ThemeSet> = OnceLock::new();
    T.get_or_init(ThemeSet::load_defaults)
}

/// Reads the grammars and themes on a thread of their own, so the first code block of a session does not hold up
/// the frame it is drawn in.
pub fn warm() {
    std::thread::spawn(|| {
        syntaxes();
        themes();
    });
}

/// The names of the bundled code themes, for `tui.theme.code`.
pub fn theme_names() -> Vec<&'static str> {
    themes().themes.keys().map(String::as_str).collect()
}

pub fn has_theme(name: &str) -> bool {
    themes().themes.contains_key(name)
}

/// The grammar for a fence's info string (`rust`, `rs`, `py`, `sh`, `rust,ignore`, `{.python}`), or `None` when
/// the language is not known; such a block keeps the plain code colour, as colours of a guessed grammar would
/// mislead more than none.
pub fn syntax_for(info: &str) -> Option<&'static SyntaxReference> {
    let token = info
        .split(|c: char| c.is_whitespace() || c == ',')
        .next()?
        .trim_matches(|c| c == '{' || c == '}')
        .trim_start_matches('.')
        .to_ascii_lowercase();
    // Names models often write that the bundled grammars know under another. TypeScript has no grammar of its
    // own here, and JavaScript's colours its code well enough.
    let token = match token.as_str() {
        "ts" | "tsx" | "typescript" | "jsx" | "mjs" | "cjs" | "javascript" => "js",
        "shell" | "console" | "zsh" | "sh" | "shellscript" => "bash",
        "python3" | "py3" => "py",
        "golang" => "go",
        "c++" => "cpp",
        "patch" => "diff",
        "yml" => "yaml",
        "jsonc" | "json5" => "json",
        other => other,
    };
    if token.is_empty() {
        return None;
    }
    let set = syntaxes();
    set.find_syntax_by_token(token)
        .filter(|s| s.name != "Plain Text")
}

/// `code`'s lines coloured as `info`'s language with the code theme named `theme`: the spans of each line, without
/// its line break. `None` when the language or the theme is not known, or the grammar fails on the text.
/// Backgrounds of the theme are left out, so the code sits on the terminal's own background like the rest.
pub fn highlight(info: &str, code: &str, theme: &str) -> Option<Vec<Vec<Span<'static>>>> {
    let syntax = syntax_for(info)?;
    let theme = themes().themes.get(theme)?;
    let mut h = HighlightLines::new(syntax, theme);
    let mut out = Vec::new();
    for line in LinesWithEndings::from(code) {
        let ranges = h.highlight_line(line, syntaxes()).ok()?;
        let spans = ranges
            .into_iter()
            .filter_map(|(style, text)| {
                let text = text.trim_end_matches(['\n', '\r']);
                (!text.is_empty()).then(|| Span::styled(text.to_string(), to_style(style)))
            })
            .collect();
        out.push(spans);
    }
    Some(out)
}

fn to_style(s: syntect::highlighting::Style) -> Style {
    let c = s.foreground;
    let mut style = Style::default().fg(Color::Rgb(c.r, c.g, c.b));
    if s.font_style.contains(FontStyle::BOLD) {
        style = style.add_modifier(Modifier::BOLD);
    }
    if s.font_style.contains(FontStyle::ITALIC) {
        style = style.add_modifier(Modifier::ITALIC);
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_found_by_the_names_models_write() {
        for (info, name) in [
            ("rust", "Rust"),
            ("rs", "Rust"),
            ("Rust,ignore", "Rust"),
            ("py", "Python"),
            ("python", "Python"),
            ("{.python}", "Python"),
            ("ts", "JavaScript"),
            ("tsx", "JavaScript"),
            ("bash", "Bourne Again Shell (bash)"),
            ("sh", "Bourne Again Shell (bash)"),
            ("json", "JSON"),
            ("diff", "Diff"),
        ] {
            assert_eq!(
                syntax_for(info).map(|s| s.name.as_str()),
                Some(name),
                "{info}"
            );
        }
        for info in ["", "text", "txt", "nosuchlanguage"] {
            assert!(syntax_for(info).is_none(), "{info}");
        }
    }

    #[test]
    fn the_code_themes_are_the_ones_the_readme_lists() {
        let mut names = theme_names();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "InspiredGitHub",
                "Solarized (dark)",
                "Solarized (light)",
                "base16-eighties.dark",
                "base16-mocha.dark",
                "base16-ocean.dark",
                "base16-ocean.light"
            ]
        );
        assert!(has_theme(&crate::theme::Theme::dark().code_theme));
        assert!(has_theme(&crate::theme::Theme::light().code_theme));
    }
}
