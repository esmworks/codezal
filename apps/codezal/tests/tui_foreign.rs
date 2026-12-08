//! The terminal UI driving another ACP agent named in the config file (tests/tui_foreign.py). Python's
//! pseudo-terminals exist only on Unix.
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
fn the_tui_drives_another_acp_agent_with_only_what_it_offers() {
    common::run_script("tui_foreign.py", "exit status 0");
}
