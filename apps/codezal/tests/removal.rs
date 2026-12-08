//! Deletions over ACP (tests/removal.py), against a provider the script plays: one that may reach outside the
//! working folder is asked about in full-access mode too, one inside the project is not.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn asks_before_a_deletion_outside_the_working_folder() {
    common::run_script("removal.py", "ok");
}
