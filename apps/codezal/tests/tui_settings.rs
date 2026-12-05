//! The terminal UI's settings in the config file and coloured code, in a pseudo-terminal
//! (tests/tui_settings.py). Python's pseudo-terminals exist only on Unix.
#![cfg(unix)]

mod common;

#[test]
fn the_config_sets_the_uis_colours_and_keys() {
    common::run_script("tui_settings.py", "exit status 0");
}
