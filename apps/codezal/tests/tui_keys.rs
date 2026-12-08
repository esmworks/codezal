//! What the terminal UI asks the terminal at start (tests/tui_keys.py): the kitty keyboard protocol turned on and
//! off where the terminal speaks it, Shift+Enter and Alt+Enter starting new lines, panels suiting the background
//! the terminal gives, and a terminal that answers nothing still getting the UI.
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
fn the_tui_asks_the_terminal_and_new_line_keys_work() {
    common::run_script("tui_keys.py", "exit status 0");
}
