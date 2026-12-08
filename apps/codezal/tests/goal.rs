//! `/goal` over ACP (tests/goal.py), against a provider the script plays: the turn goes back to the goal until
//! the model says it is done or blocked, and a paused goal stays across opening the session again.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_goal_runs_until_the_model_says_it_is_done_and_can_be_paused() {
    common::run_script("goal.py", "ok");
}
