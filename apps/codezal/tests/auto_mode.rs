//! Auto mode over ACP (tests/auto_mode.py), against a provider the script plays as agent and reviewer: a call the
//! reviewer allows runs unasked, anything else it says is put to the person, and what every mode asks about or a
//! kept rule refuses never reaches it.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn auto_mode_asks_only_what_the_reviewer_does_not_allow() {
    common::run_script("auto_mode.py", "ok");
}
