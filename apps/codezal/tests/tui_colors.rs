//! The terminal UI's colours brought down to what the terminal takes (tests/tui_colors.py): 24-bit where
//! COLORTERM says so, the palette's nearest otherwise, none with NO_COLOR.
#![cfg(unix)]

mod common;

#[test]
fn colours_fit_the_terminal() {
    common::run_script("tui_colors.py", "exit status 0");
}
