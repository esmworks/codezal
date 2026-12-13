//! A search engine in place of the provider's own search, over ACP (tests/web_search_engine.py): a provider without
//! a search gets `web_search`, and its calls go to the SearXNG instance the config names.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn a_provider_without_search_searches_with_the_config_s_engine() {
    common::run_script("web_search_engine.py", "ok");
}
