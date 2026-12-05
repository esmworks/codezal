//! Branching a conversation at an earlier message over ACP (tests/branch.py), against a provider the script plays:
//! the branch starts with the history before that message, is listed with the session it came from, goes on on
//! its own, and leaves that session and the files as they were.

mod common;

#[test]
fn a_branch_starts_at_a_message_and_leaves_the_conversation_it_came_from() {
    common::run_script("branch.py", "ok");
}

/// The same from the terminal UI in a pseudo-terminal (tests/tui_branch.py), with /branch and /branches. Python's
/// pseudo-terminals exist only on Unix.
#[cfg(unix)]
#[test]
fn the_terminal_ui_branches_with_branch_and_switches_with_branches() {
    common::run_script("tui_branch.py", "exit status 0");
}
