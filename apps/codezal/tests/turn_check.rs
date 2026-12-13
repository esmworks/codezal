//! Checks at the end of the model's answer over ACP (tests/turn_check.py): an empty answer is sent back once.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn an_empty_answer_is_sent_back_once() {
    common::run_script("turn_check.py", "ok");
}
