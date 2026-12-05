//! `codezal exec` for scripts (tests/exec_json.py): `--json` events, `-o`, `--continue` and `--resume`.

mod common;

#[test]
fn exec_serves_scripts_and_goes_on_with_a_session() {
    common::run_script("exec_json.py", "ok");
}
