//! The session picker and its archive in the terminal UI (tests/tui_sessions.py): leaving without a message keeps
//! no session, and Ctrl+A moves a session to the archive Tab reaches and back. Python's pseudo-terminals exist only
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
fn the_picker_archives_with_ctrl_a_and_lists_the_archive_after_tab() {
    common::run_script("tui_sessions.py", "exit status 0");
}
