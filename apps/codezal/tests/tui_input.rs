//! Editing the input of the terminal UI in a pseudo-terminal (tests/tui_input.py): Ctrl+W, Ctrl+R, Ctrl+G and
//! `!command`. Python's pseudo-terminals exist only on Unix.
#![cfg(unix)]

mod common;

#[test]
fn the_input_edits_by_words_searches_runs_commands_and_opens_an_editor() {
    common::run_script("tui_input.py", "exit status 0");
}
