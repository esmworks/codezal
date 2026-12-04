//! web_fetch over ACP (tests/web_fetch.py), against a provider the script plays that also serves the page: asked
//! about in the asking mode and not fetched when rejected, run unasked in full access, the page given as Markdown.

mod common;

#[test]
fn web_fetch_is_asked_about_and_gives_markdown() {
    common::run_script("web_fetch.py", "ok");
}
