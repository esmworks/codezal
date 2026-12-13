//! A subagent in a worktree of its own, over ACP (tests/subagent_worktree.py): its changes stay there.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_subagent_s_changes_stay_in_its_worktree() {
    common::run_script("subagent_worktree.py", "ok");
}
