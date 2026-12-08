//! Turns the agent starts on its own, in the terminal UI in a pseudo-terminal (tests/tui_wake.py): a background
//! command's end wakes the idle session, and the alarm the model set shows in the status line and the list, where
//! it is taken back. Python's pseudo-terminals exist only on Unix.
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
fn an_idle_session_wakes_for_a_commands_end_and_shows_its_alarm() {
    common::run_script("tui_wake.py", "exit status 0");
}
