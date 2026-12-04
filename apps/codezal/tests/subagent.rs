//! Subagents over ACP (tests/subagent.py), against a provider the script plays: two running together, a
//! permission question passed to the parent, continuing one, and cancelling one.

use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn subagents_run_together_ask_through_the_parent_and_stop_with_it() {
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
        .arg(here.join("tests/subagent.py"))
        .arg(env!("CARGO_BIN_EXE_codezal"))
        .arg(scratch.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("ok"), "{stdout}");
}
