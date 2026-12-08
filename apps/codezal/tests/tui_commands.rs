//! Session commands of the terminal UI in a pseudo-terminal (tests/tui_commands.py): /thinking, /rename, /export,
//! /copy, /status and /diff. Python's pseudo-terminals exist only on Unix.
#![cfg(unix)]
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn the_tui_sets_thinking_names_exports_copies_and_shows_status_and_diff() {
    common::run_script("tui_commands.py", "exit status 0");
}
