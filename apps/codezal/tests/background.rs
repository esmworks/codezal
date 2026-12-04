//! Background commands over ACP (tests/background.py), against a provider the script plays: one is started, waited
//! on until it prints a line, the model hears that it ended, and closing the session stops one still running.
//! The script finds the command with `ps`, which Windows has not.
#![cfg(unix)]

mod common;

#[test]
fn background_commands_are_waited_on_reported_and_stopped_with_the_session() {
    common::run_script("background.py", "ok");
}
