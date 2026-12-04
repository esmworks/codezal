//! Going back to an earlier message over ACP (tests/rewind.py), against a provider the script plays: the files
//! and the history go back and forward again with redo.

use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn goes_back_to_a_message_with_its_files_and_forward_again() {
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
        .arg(here.join("tests/rewind.py"))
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

/// The same from the terminal UI in a pseudo-terminal (tests/tui_rewind.py). Python's pseudo-terminals exist only on
/// Unix.
#[cfg(unix)]
#[test]
fn the_terminal_ui_goes_back_with_double_esc_and_forward_with_redo() {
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
        .arg(here.join("tests/tui_rewind.py"))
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
