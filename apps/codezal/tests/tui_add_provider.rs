//! Adding a provider at an address of one's own from `/providers` › Other (tests/tui_add_provider.py). Python's
//! pseudo-terminals exist only on Unix.
#![cfg(unix)]
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_provider_at_an_address_of_ones_own_is_added_from_the_tui() {
    common::run_script("tui_add_provider.py", "exit status 0");
}
