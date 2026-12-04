//! Smoke test of the terminal UI in a pseudo-terminal (tests/tui_smoke.py), against the scripted provider.
//! Python's pseudo-terminals exist only on Unix.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn tui_chats_runs_tools_and_quits_cleanly() {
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
    let mut fake = Command::new("python3")
        .arg("-I")
        .arg(here.join("../../tools/acp-record/fake_provider.py"))
        .arg("0")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut port = String::new();
    BufReader::new(fake.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let out = Command::new("python3")
        .arg("-I")
        .arg(here.join("tests/tui_smoke.py"))
        .arg(scratch.path())
        .arg(port.trim())
        .arg(env!("CARGO_BIN_EXE_codezal"))
        .output()
        .unwrap();
    let _ = fake.kill();
    let _ = fake.wait();
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{report}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!report.contains(": NO"), "{report}");
    assert!(report.contains("exit status 0"), "{report}");
}

/// Ctrl-C in `codezal exec` cancels the turn (exit 130) rather than killing the agent with the terminal's signal.
#[test]
fn exec_ctrl_c_cancels_the_turn() {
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
    let mut fake = Command::new("python3")
        .arg("-I")
        .arg(here.join("../../tools/acp-record/fake_provider.py"))
        .arg("0")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut port = String::new();
    BufReader::new(fake.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let out = Command::new("python3")
        .arg("-I")
        .arg(here.join("tests/exec_ctrlc.py"))
        .arg(scratch.path())
        .arg(port.trim())
        .arg(env!("CARGO_BIN_EXE_codezal"))
        .output()
        .unwrap();
    let _ = fake.kill();
    let _ = fake.wait();
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(report.contains("exit 130"), "{report}");
}
