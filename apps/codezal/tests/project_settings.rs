//! A project's settings (tests/project_settings.py): its `.codezal/config.json`, limited to what a repository may
//! set, under the config file's entry for it.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_project_sets_its_sessions_mode_model_and_thinking() {
    common::run_script("project_settings.py", "ok");
}
