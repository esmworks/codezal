//! Calls that only read, run together, over ACP (tests/parallel_tools.py), against a provider the script plays
//! that also serves the pages: two fetches served only once both are requested, results in the order given, and
//! in the asking mode every question before either page is requested.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn calls_that_only_read_run_together_and_answer_in_order() {
    common::run_script("parallel_tools.py", "ok");
}
