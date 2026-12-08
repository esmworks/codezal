//! `codezal exec` for scripts (tests/exec_json.py): `--json` events, `-o`, `--continue` and `--resume`.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn exec_serves_scripts_and_goes_on_with_a_session() {
    common::run_script("exec_json.py", "ok");
}
