//! Plan mode in the terminal UI: Shift+Tab to plan, the plan drawn, and the offer to carry it out, in a
//! pseudo-terminal (tests/tui_plan.py), against a provider the script plays. Python's pseudo-terminals exist only
//! on Unix.
#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn shift_tab_plans_and_the_plan_is_offered_to_carry_out() {
    if !Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        eprintln!("python3 not found; skipping");
        return;
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let scratch = tempfile::tempdir().unwrap();
    let out = Command::new("python3")
        .arg("-I")
        .arg(here.join("tests/tui_plan.py"))
        .arg(env!("CARGO_BIN_EXE_codezal"))
        .arg(scratch.path())
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{report}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(report.contains("exit status 0"), "{report}");
}
