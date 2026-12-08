//! The terminal UI's settings in the config file and coloured code, in a pseudo-terminal
//! (tests/tui_settings.py). Python's pseudo-terminals exist only on Unix.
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
fn the_config_sets_the_uis_colours_and_keys() {
    common::run_script("tui_settings.py", "exit status 0");
}
