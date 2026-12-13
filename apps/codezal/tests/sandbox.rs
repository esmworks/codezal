//! Commands in the sandbox mode over ACP (tests/sandbox.py): a write the sandbox refuses is asked about before
//! it runs again outside the sandbox.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_refused_write_is_asked_about_before_running_outside_the_sandbox() {
    common::run_script("sandbox.py", "ok");
}
