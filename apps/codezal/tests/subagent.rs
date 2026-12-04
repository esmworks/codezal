//! Subagents over ACP (tests/subagent.py), against a provider the script plays: two running together, a
//! permission question passed to the parent, continuing one, and cancelling one.

mod common;

#[test]
fn subagents_run_together_ask_through_the_parent_and_stop_with_it() {
    common::run_script("subagent.py", "ok");
}
