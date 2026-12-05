//! Short labels for the status line and the pickers: context use, cost, cache share, token counts and paths.

/// Context use as tokens and a share of the window. Tokens are shown because a short conversation stays under 1%
/// of a large window for a while, and a bare "0%" reads as if nothing were counted.
pub(crate) fn context_label(used: u64, size: u64) -> String {
    let pct = match (used * 100).checked_div(size) {
        None => return format!("context {}", tokens(used)),
        Some(0) if used > 0 => "<1%".to_string(),
        Some(p) => format!("{p}%"),
    };
    format!("context {}/{} {pct}", tokens(used), tokens(size))
}

/// What the session has cost: cents and below with a third digit, so the first calls of a cheap model do not
/// read as nothing.
pub(crate) fn cost_label(c: &codezal_protocol::Cost) -> String {
    let digits = if c.amount < 1.0 { 3 } else { 2 };
    match c.currency.as_str() {
        "USD" => format!("${:.*}", digits, c.amount),
        other => format!("{:.*} {other}", digits, c.amount),
    }
}

/// Tokens read from the prompt cache and their share of all input: how much of each request was not paid for
/// again in full.
pub(crate) fn cache_label(read: u64, input: u64) -> String {
    match (read * 100).checked_div(input) {
        Some(p) => format!("cache {} {p}%", tokens(read)),
        None => format!("cache {}", tokens(read)),
    }
}

pub(crate) fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=9_999 => format!("{:.1}k", n as f64 / 1000.0),
        10_000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// Writes the home folder as `~`.
pub fn home_relative(path: &str) -> String {
    // Windows has `USERPROFILE` where Unix has `HOME`, and separates folders with `\\` as well.
    let Some(home) = ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|h| h.to_string_lossy().into_owned())
        .find(|h| !h.is_empty())
    else {
        return path.to_string();
    };
    let home = home.trim_end_matches(['/', '\\']);
    if home.is_empty() {
        return path.to_string();
    }
    match path.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Keeps the end of `path` within `width` characters, marking a cut with `…`.
pub(super) fn fit_path(path: &str, width: usize) -> String {
    let n = path.chars().count();
    if n <= width {
        return path.to_string();
    }
    if width < 2 {
        return String::new();
    }
    let tail: String = path.chars().skip(n - (width - 1)).collect();
    format!("…{tail}")
}
