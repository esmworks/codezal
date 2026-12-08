//! Side chats over ACP (tests/review.py), against a provider the script plays: a copy of the conversation in plan
//! mode, left out of the list, one per session, and made a session of its own on request.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_shadow_review_reads_the_changed_files_out_of_sight_and_keeps_its_findings() {
    common::run_script("review.py", "ok");
}
