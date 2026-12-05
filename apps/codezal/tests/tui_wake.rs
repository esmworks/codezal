//! Turns the agent starts on its own, in the terminal UI in a pseudo-terminal (tests/tui_wake.py): a background
//! command's end wakes the idle session, and the alarm the model set shows in the status line and the list, where
//! it is taken back. Python's pseudo-terminals exist only on Unix.
#![cfg(unix)]

mod common;

#[test]
fn an_idle_session_wakes_for_a_commands_end_and_shows_its_alarm() {
    common::run_script("tui_wake.py", "exit status 0");
}
