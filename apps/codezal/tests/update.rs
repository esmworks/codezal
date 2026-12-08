//! `codezal update` (tests/update.py), against npm played by the script.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_newer_release_is_found_and_how_to_install_it_is_said() {
    common::run_script("update.py", "ok");
}
