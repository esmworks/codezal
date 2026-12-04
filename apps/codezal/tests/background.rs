//! Background commands over ACP (tests/background.py), against a provider the script plays: one is started, waited
//! on until it prints a line, the model hears that it ended, and closing the session stops one still running.
//! The script finds the command with `ps`, which Windows has not.
#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn background_commands_are_waited_on_reported_and_stopped_with_the_session() {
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
        .arg(here.join("tests/background.py"))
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
