//! Notices that the terminal UI waits for the person, in a pseudo-terminal that reports focus
//! (tests/tui_notify.py). Python's pseudo-terminals exist only on Unix.
#![cfg(unix)]

mod common;

#[test]
fn the_ui_notifies_only_while_the_terminal_is_out_of_focus() {
    common::run_script("tui_notify.py", "exit status 0");
}
