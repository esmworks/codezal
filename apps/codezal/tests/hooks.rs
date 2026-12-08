//! Hooks (tests/hooks.py): commands from the user's settings that run before a prompt, around tool calls and at the
//! end of a turn, and can refuse or send the model back to work.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn hooks_check_prompts_and_calls_and_can_keep_a_turn_going() {
    common::run_script("hooks.py", "ok");
}
