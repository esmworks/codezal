//! Codezal's colours laid over the timeline's own, so the window reads as Codezal: a warm near-black that does
//! not lean blue, a neutral accent, one blue that only means "this can be pressed", and status colours from the
//! same family as the diff's.
//!
//! The values are the design tokens of Codezal's earlier desktop app. Translucent ones are written as eight-digit
//! hex, since the theme takes nothing else and silently drops a value it cannot read.

use serde_json::{Map, Value};

pub const ID: &str = "codezal";

fn tokens(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Value::String((*v).to_owned())))
        .collect()
}

const DARK: &[(&str, &str)] = &[
    ("background-bg-deep", "#0f0f0eff"),
    ("background-bg-base", "#141413ff"),
    ("background-bg-layer-01", "#1e1e1dff"),
    ("background-bg-layer-02", "#242423ff"),
    ("background-bg-layer-03", "#292928ff"),
    ("background-bg-layer-04", "#2f2f2eff"),
    ("background-bg-contrast", "#292928ff"),
    ("background-bg-accent", "#e9e9e7ff"),
    ("border-border-base", "#ffffff14"),
    ("border-border-muted", "#ffffff0f"),
    ("border-border-strong", "#ffffff24"),
    ("text-text-base", "#e9e9e7ff"),
    ("text-text-muted", "#b3b3afff"),
    ("text-text-faint", "#90908bff"),
    ("text-text-accent", "#6cb6ffff"),
    ("text-text-accent-hover", "#9ccdffff"),
    ("icon-icon-base", "#e9e9e7ff"),
    ("icon-icon-muted", "#b3b3afff"),
    ("icon-icon-faint", "#90908bff"),
    ("state-fg-success", "#3fb950ff"),
    ("state-fg-danger", "#f85149ff"),
    ("state-fg-warning", "#d29922ff"),
    ("state-fg-info", "#6cb6ffff"),
    ("state-bg-success", "#3fb95029"),
    ("state-bg-danger", "#f8514929"),
    ("state-bg-warning", "#d2992229"),
    ("state-bg-info", "#6cb6ff29"),
    ("state-border-success", "#3fb95066"),
    ("state-border-danger", "#f8514966"),
    ("state-border-warning", "#d2992266"),
    ("state-border-info", "#6cb6ff66"),
];

const LIGHT: &[(&str, &str)] = &[
    ("background-bg-deep", "#f0f0efff"),
    ("background-bg-base", "#ffffffff"),
    ("background-bg-layer-01", "#ffffffff"),
    ("background-bg-layer-02", "#fafafaff"),
    ("background-bg-layer-03", "#f4f4f3ff"),
    ("background-bg-layer-04", "#ededecff"),
    ("background-bg-contrast", "#e5e5e5ff"),
    ("background-bg-accent", "#2b3238ff"),
    ("border-border-base", "#10182814"),
    ("border-border-muted", "#1018280d"),
    ("border-border-strong", "#10182826"),
    ("text-text-base", "#1c2126ff"),
    ("text-text-muted", "#3a4249ff"),
    ("text-text-faint", "#5f676fff"),
    ("text-text-accent", "#0969daff"),
    ("text-text-accent-hover", "#0a4b9cff"),
    ("icon-icon-base", "#1c2126ff"),
    ("icon-icon-muted", "#3a4249ff"),
    ("icon-icon-faint", "#5f676fff"),
    ("state-fg-success", "#197a35ff"),
    ("state-fg-danger", "#cf222eff"),
    ("state-fg-warning", "#8a5c00ff"),
    ("state-fg-info", "#0969daff"),
    ("state-bg-success", "#dafbe1ff"),
    ("state-bg-danger", "#ffebe9ff"),
    ("state-bg-warning", "#fff8c5ff"),
    ("state-bg-info", "#ddf4ffff"),
    ("state-border-success", "#1a7f3766"),
    ("state-border-danger", "#cf222e66"),
    ("state-border-warning", "#8a5c0066"),
    ("state-border-info", "#0969da66"),
];

/// Adds the theme once; the view makes it the active one.
pub fn register() {
    static DONE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    DONE.get_or_init(|| {
        session_view::themes::register(ID, "Codezal", [tokens(LIGHT), tokens(DARK)])
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value the theme cannot read is dropped without a word, and the timeline's own colour shows instead.
    #[test]
    fn every_colour_is_one_the_theme_reads() {
        for (k, v) in DARK.iter().chain(LIGHT) {
            assert!(rune::color::hex(v).is_some(), "{k} = {v}");
        }
    }
}
