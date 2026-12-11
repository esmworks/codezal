//! A summary cut off at its length limit (tests/summary_cut.py): asked again once with more room, and not asked
//! before every call once it has failed.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn widens_a_cut_summary_and_backs_off_after_a_failure() {
    common::run_script("summary_cut.py", "ok");
}
