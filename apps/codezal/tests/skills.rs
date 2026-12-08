//! Side chats over ACP (tests/skills.py), against a provider the script plays: a copy of the conversation in plan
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
fn a_skill_turned_off_is_neither_offered_nor_run() {
    common::run_script("skills.py", "ok");
}
