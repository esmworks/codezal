//! The terminal UI as a terminal shows it (tests/tui_screen.py, on the screen tests/tuiterm.py keeps): the cost in
//! the status line, wide characters, redrawing at a new size, and the terminal's modes put back on quitting.
#![cfg(unix)]

mod common;

#[test]
fn the_screen_holds_what_a_terminal_would_show() {
    common::run_script("tui_screen.py", "exit status 0");
}
