//! Subagents in the background, over ACP (tests/subagent_background.py): the answer wakes the session.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_background_subagent_s_answer_wakes_the_session() {
    common::run_script("subagent_background.py", "ok");
}
