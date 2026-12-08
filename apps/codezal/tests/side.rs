//! Side chats over ACP (tests/side.py), against a provider the script plays: a copy of the conversation in plan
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
fn a_side_chat_reads_the_conversation_changes_nothing_and_can_be_made_its_own() {
    common::run_script("side.py", "ok");
}
