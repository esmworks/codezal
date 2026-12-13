//! Clearing old tool output over ACP (tests/clear_output.py): once the context is full enough to compact, the
//! output of older reads is cleared instead of summarised.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn old_tool_output_is_cleared_before_the_history_is_summarised() {
    common::run_script("clear_output.py", "ok");
}
