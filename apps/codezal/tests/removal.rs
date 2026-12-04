//! Deletions over ACP (tests/removal.py), against a provider the script plays: one that may reach outside the
//! working folder is asked about in full-access mode too, one inside the project is not.

use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn asks_before_a_deletion_outside_the_working_folder() {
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
        .arg(here.join("tests/removal.py"))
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
