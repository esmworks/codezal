//! Compaction that counts in measured tokens (tests/measured_scale.py), against a provider the script plays.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn clearing_and_summaries_free_what_they_count_on_when_tokens_outnumber_the_estimate() {
    common::run_script("measured_scale.py", "ok");
}
