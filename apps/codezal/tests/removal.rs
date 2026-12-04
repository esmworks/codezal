//! Deletions over ACP (tests/removal.py), against a provider the script plays: one that may reach outside the
//! working folder is asked about in full-access mode too, one inside the project is not.

mod common;

#[test]
fn asks_before_a_deletion_outside_the_working_folder() {
    common::run_script("removal.py", "ok");
}
