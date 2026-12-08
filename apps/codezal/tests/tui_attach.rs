//! Files named with @ and picture files pasted into the input, in the terminal UI in a
//! pseudo-terminal (tests/tui_attach.py), against a provider the script plays. Python's pseudo-terminals exist only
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
fn at_names_a_file_and_a_pasted_picture_path_is_sent_as_a_picture() {
    common::run_script("tui_attach.py", "exit status 0");
}
