//! An edit asked about over ACP carries the change it would make (tests/edit_preview.py), against a provider the
//! script plays.

mod common;

#[test]
fn an_edit_asked_about_shows_its_change() {
    common::run_script("edit_preview.py", "ok");
}
