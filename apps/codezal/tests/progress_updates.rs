//! The notes a model writes between its tool calls (tests/progress_updates.py), against a provider the script plays.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_models_notes_between_tool_calls_reach_the_person_and_go_back_as_thinking() {
    common::run_script("progress_updates.py", "ok");
}
