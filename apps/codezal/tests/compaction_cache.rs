//! A summary read from the conversation's cache (tests/compaction_cache.py), against a provider the script plays.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_summary_is_asked_at_the_end_of_the_conversation_the_turn_sent() {
    common::run_script("compaction_cache.py", "ok");
}
