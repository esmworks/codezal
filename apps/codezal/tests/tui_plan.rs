//! Plan mode in the terminal UI: Shift+Tab to plan, the plan drawn, and the offer to carry it out, in a
//! pseudo-terminal (tests/tui_plan.py), against a provider the script plays. Python's pseudo-terminals exist only
//! on Unix.
#![cfg(unix)]
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

#[test]
fn shift_tab_plans_and_the_plan_is_offered_to_carry_out() {
    common::run_script("tui_plan.py", "exit status 0");
}
