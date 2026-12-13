//! What the end-to-end tests share: they drive codezal from Python scripts, against providers those scripts play.
// Each test file is its own crate and uses only some of this.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Set to skip the tests that need Python where it is not installed.
const SKIP: &str = "CODEZAL_SKIP_PYTHON_TESTS";

/// Whether python3 can run the test. Without it the test fails, since a skip only shows with `--nocapture` and
/// would leave a test that never ran looking passed; with CODEZAL_SKIP_PYTHON_TESTS set it is skipped instead.
pub fn python() -> bool {
    let found = Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if found {
        return true;
    }
    if std::env::var_os(SKIP).is_some() {
        eprintln!("python3 not found and {SKIP} is set; skipping");
        return false;
    }
    panic!("python3 not found: this test drives codezal from a Python script. Install it, or set {SKIP}=1 to skip.");
}

/// The folder of this package, where `tests/` is.
pub fn here() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The repository's root.
pub fn repo() -> PathBuf {
    here().join("../..").canonicalize().unwrap()
}

/// Runs `tests/<script>` with the codezal binary and a scratch folder, and checks that it exited cleanly and
/// printed `done`: `ok` from a script over ACP, `exit status 0` from one that drives the terminal UI.
pub fn run_script(script: &str, done: &str) {
    if !python() {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let out = Command::new("python3")
        // The scripted providers count the calls a turn makes; a script that tests the title turns it on again.
        .env("CODEZAL_AUTO_TITLE", "0")
        .arg("-I")
        .arg(here().join("tests").join(script))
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
    assert!(report.contains(done), "{report}");
}
