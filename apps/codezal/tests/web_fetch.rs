//! web_fetch over ACP (tests/web_fetch.py), against a provider the script plays that also serves the page: asked
//! about in the asking and plan modes and not fetched when rejected, "always allow" kept to the site, run unasked
//! in full access, the page given as Markdown.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn web_fetch_is_asked_about_per_site_and_gives_markdown() {
    common::run_script("web_fetch.py", "ok");
}
