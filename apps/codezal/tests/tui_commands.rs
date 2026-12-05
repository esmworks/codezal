//! Session commands of the terminal UI in a pseudo-terminal (tests/tui_commands.py): /thinking, /rename, /export
//! and /copy. Python's pseudo-terminals exist only on Unix.
#![cfg(unix)]

mod common;

#[test]
fn the_tui_sets_thinking_names_exports_and_copies() {
    common::run_script("tui_commands.py", "exit status 0");
}
