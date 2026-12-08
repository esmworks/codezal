//! Permission rules kept beyond a session (tests/permissions.py), against a provider the script plays: the config
//! file's and a project's refusals, and "always" and "never" answers kept for the next codezal.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn permission_rules_outlive_the_session() {
    common::run_script("permissions.py", "ok");
}
