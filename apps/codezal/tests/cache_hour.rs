//! A turn's prompt cached for an hour (tests/cache_hour.py), against a provider the script plays.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_turn_that_asks_for_an_hour_marks_its_requests_and_their_keeping_with_it() {
    common::run_script("cache_hour.py", "ok");
}
