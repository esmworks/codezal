//! The provider's cache kept alive after a turn (tests/keep_warm.py), against a provider the script plays.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_turns_cache_is_kept_alive_after_it_until_the_next_turn_or_a_miss() {
    common::run_script("keep_warm.py", "ok");
}
