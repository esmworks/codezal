//! The terminal UI inside a real tmux (tests/tui_tmux.py), with tmux's mouse support off and on: keys, a paste, a
//! click and a drag reach codezal, and the text dragged over is copied through tmux. Passes saying so without tmux.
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
fn the_tui_works_inside_tmux() {
    common::run_script("tui_tmux.py", "exit status 0");
}
