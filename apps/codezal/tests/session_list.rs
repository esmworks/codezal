//! The stored session list over ACP (tests/session_list.py): a session closed before its first message leaves no
//! file, one with a message is listed, and archiving marks it in the list until it is taken back out.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_session_is_kept_from_its_first_message_and_archiving_marks_it() {
    common::run_script("session_list.py", "ok");
}
