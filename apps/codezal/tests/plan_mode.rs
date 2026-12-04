//! Plan mode over ACP (tests/plan_mode.py), against a provider the script plays: nothing that writes runs, a
//! command that only reads runs unasked, and the model is told it is planning.

mod common;

#[test]
fn plan_mode_changes_nothing_and_reads_unasked() {
    common::run_script("plan_mode.py", "ok");
}
