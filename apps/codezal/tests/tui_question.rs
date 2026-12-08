//! The model's questions in the terminal UI, in a pseudo-terminal (tests/tui_question.py): a choice by its number,
//! an answer typed in one's own words, the answers on the call, and Ctrl+C closing a waiting question. Python's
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
fn the_tui_asks_the_models_questions_and_sends_the_answers() {
    common::run_script("tui_question.py", "exit status 0");
}
