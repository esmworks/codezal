//! Compaction over ACP (tests/compaction.py), against a provider the script plays: one started by a large tool
//! output in the middle of a turn, then one asked for with `/compact` and a focus.

mod common;

#[test]
fn compacts_mid_turn_and_on_request() {
    common::run_script("compaction.py", "ok");
}
