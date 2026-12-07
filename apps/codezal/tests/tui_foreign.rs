//! The terminal UI driving another ACP agent named in the config file (tests/tui_foreign.py). Python's
//! pseudo-terminals exist only on Unix.
#![cfg(unix)]

mod common;

#[test]
fn the_tui_drives_another_acp_agent_with_only_what_it_offers() {
    common::run_script("tui_foreign.py", "exit status 0");
}
