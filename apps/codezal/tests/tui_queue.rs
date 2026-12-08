//! Messages that wait for the running turn (Tab) and messages typed before (↑ ↓), in the terminal UI in a
//! pseudo-terminal (tests/tui_queue.py), against a provider the script plays. Python's pseudo-terminals exist only
//! on Unix.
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
fn tab_waits_for_the_turn_and_up_brings_back_earlier_messages() {
    common::run_script("tui_queue.py", "exit status 0");
}
