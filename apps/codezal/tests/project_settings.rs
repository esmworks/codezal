//! A project's settings (tests/project_settings.py): its `.codezal/config.json`, limited to what a repository may
//! set, under the config file's entry for it.

mod common;

#[test]
fn a_project_sets_its_sessions_mode_model_and_thinking() {
    common::run_script("project_settings.py", "ok");
}
