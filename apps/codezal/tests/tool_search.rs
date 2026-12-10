//! MCP tools held back until the model loads them (tests/tool_search.py), against a model and a server the script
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
fn many_mcp_tools_are_declared_once_the_model_searches_for_them() {
    common::run_script("tool_search.py", "ok");
}
