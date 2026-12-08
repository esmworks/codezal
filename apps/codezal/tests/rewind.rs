//! Going back to an earlier message over ACP (tests/rewind.py), against a provider the script plays: the files
//! and the history go back and forward again with redo.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn goes_back_to_a_message_with_its_files_and_forward_again() {
    common::run_script("rewind.py", "ok");
}

/// The same from the terminal UI in a pseudo-terminal (tests/tui_rewind.py). Python's pseudo-terminals exist only on
/// Unix.
#[cfg(unix)]
#[test]
fn the_terminal_ui_goes_back_with_double_esc_and_forward_with_redo() {
    common::run_script("tui_rewind.py", "exit status 0");
}
