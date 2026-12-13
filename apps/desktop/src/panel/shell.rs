//! A command named on one line: the lists of what runs and the headings of a command's output have room for one.

/// The command's first line, with a mark when more follows: the card and a heading have room for one.
pub fn first_line(command: &str) -> String {
    let mut lines = command
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty());
    let first = lines.next().unwrap_or("").trim_start().to_owned();
    if lines.next().is_some() {
        format!("{first} …")
    } else {
        first
    }
}

#[cfg(test)]
mod tests {
    use super::first_line;

    #[test]
    fn a_long_command_shows_its_first_line_and_says_more_follows() {
        assert_eq!(first_line("cargo test"), "cargo test");
        assert_eq!(
            first_line("\n  python3 - <<'EOF'\np='x'\nEOF\n"),
            "python3 - <<'EOF' …"
        );
    }
}
