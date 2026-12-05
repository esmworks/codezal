//! Permission rules kept beyond a session (tests/permissions.py), against a provider the script plays: the config
//! file's and a project's refusals, and "always" and "never" answers kept for the next codezal.

mod common;

#[test]
fn permission_rules_outlive_the_session() {
    common::run_script("permissions.py", "ok");
}
