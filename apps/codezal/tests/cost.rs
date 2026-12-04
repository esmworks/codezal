//! What a session costs, over ACP (tests/cost.py), against a provider the script plays: each priced call adds to
//! the session's total, a subagent's calls count for its parent, the total survives a restart, and a model with no
//! price adds nothing.

mod common;

#[test]
fn a_session_reports_what_its_model_calls_cost() {
    common::run_script("cost.py", "ok");
}
