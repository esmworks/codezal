//! web_search over ACP (tests/web_search.py), against an Anthropic provider the script plays: offered to the model,
//! asked about in the asking mode with "always allow" covering later searches, made as a request of its own to the
//! same provider, and its answer and pages given to the model.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn web_search_asks_the_provider_and_gives_its_answer() {
    common::run_script("web_search.py", "ok");
}
