//! Plan mode over ACP (tests/plan_mode.py), against a provider the script plays: nothing that writes runs, a
//! command that only reads runs unasked, and the model is told it is planning.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn plan_mode_changes_nothing_and_reads_unasked() {
    common::run_script("plan_mode.py", "ok");
}
