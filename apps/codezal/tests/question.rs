//! The `question` tool over ACP (tests/question.py), against a provider the script plays: the extension method for
//! a client that takes it, permission requests for one that does not, dismissing, cancelling, bad questions, and
//! `codezal exec` telling the model that no one answers.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn the_models_questions_reach_the_person_the_way_the_client_allows() {
    common::run_script("question.py", "ok");
}
