//! MCP tools held back and run through a search (tests/tool_search.py), against a model and a server the script
//! plays.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn many_mcp_tools_are_run_through_a_search_and_the_tool_list_stays_the_same() {
    common::run_script("tool_search.py", "ok");
}
