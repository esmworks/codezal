//! `codezal mcp` and signing in to an MCP server (tests/mcp_cli.py), against an MCP server and an authorization
//! server the script plays, with a stand-in browser.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
#![cfg(unix)]

mod common;

#[test]
fn mcp_servers_are_added_listed_and_signed_in_to() {
    common::run_script("mcp_cli.py", "ok");
}
