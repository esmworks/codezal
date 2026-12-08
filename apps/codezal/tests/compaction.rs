//! Compaction over ACP (tests/compaction.py), against a provider the script plays: one started by a large tool
//! output in the middle of a turn, then one asked for with `/compact` and a focus.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn compacts_mid_turn_and_on_request() {
    common::run_script("compaction.py", "ok");
}
