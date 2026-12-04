//! Compaction over ACP (tests/compaction.py), against a provider the script plays: one started by a large tool
//! output in the middle of a turn, then one asked for with `/compact` and a focus.

use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn compacts_mid_turn_and_on_request() {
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
        .arg(here.join("tests/compaction.py"))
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
