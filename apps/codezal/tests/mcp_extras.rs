//! An MCP server's prompts, resources and per-server tool options (tests/mcp_extras.py), against a model and
//! servers the script plays.

mod common;

#[test]
fn mcp_prompts_resources_and_tool_options_reach_the_model() {
    common::run_script("mcp_extras.py", "ok");
}
