//! `codezal exec --worktree` (tests/exec_worktree.py): the turn works in a worktree of its own, kept with its work
//! and removed when it changed nothing.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn exec_works_in_a_worktree_of_its_own_when_asked() {
    common::run_script("exec_worktree.py", "ok");
}
