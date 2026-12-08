//! `/review` and `/init` over ACP (tests/review_init.py), against a provider the script plays: a review turn
//! refuses edits without changing the session's mode, the next turn edits, `/init` reaches the model as the
//! instruction to write AGENTS.md, and the session state lists instruction files and MCP servers.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn review_refuses_edits_for_its_turn_and_init_asks_for_agents_md() {
    common::run_script("review_init.py", "ok");
}
