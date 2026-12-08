//! Smoke test of the terminal UI in a pseudo-terminal (tests/tui_smoke.py), against the scripted provider.
//! Python's pseudo-terminals exist only on Unix.
#![cfg(unix)]
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

#[test]
fn tui_chats_runs_tools_and_quits_cleanly() {
    if !common::python() {
        return;
    }
    let here = common::here();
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
    if !common::python() {
        return;
    }
    let here = common::here();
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
