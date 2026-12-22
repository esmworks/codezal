//! What a turn is said to have used over ACP (tests/turn_usage.py), against a provider the script plays: the calls of
//! a turn that failed, of a subagent that failed and of one in the background are counted too.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_turn_counts_its_calls_and_its_subagents_whichever_way_they_end() {
    common::run_script("turn_usage.py", "ok");
}
