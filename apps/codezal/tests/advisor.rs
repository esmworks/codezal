//! The advisor tool over ACP (tests/advisor.py): the conversation goes to the config's advisor model.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn the_advisor_model_gets_the_conversation_and_its_advice_comes_back() {
    common::run_script("advisor.py", "ok");
}
