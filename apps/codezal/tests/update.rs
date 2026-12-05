//! `codezal update` (tests/update.py), against npm played by the script.

mod common;

#[test]
fn a_newer_release_is_found_and_how_to_install_it_is_said() {
    common::run_script("update.py", "ok");
}
