//! A session titled by its model over ACP (tests/session_title.py), after its first answer.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn the_model_titles_a_new_session_once() {
    common::run_script("session_title.py", "ok");
}
