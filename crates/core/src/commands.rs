//! `/init` and `/review`: commands the engine turns into an ordinary turn with written-out instructions, so every
//! client that shows the announced commands gets them, not only codezal's own terminal UI.
//!
//! `/init` asks the model to explore the project and write or improve its `AGENTS.md`. `/review [target]` asks it
//! to review changes, and the session refuses edits for that one turn ([`crate::session::Session`] keeps the flag
//! with the turn, so it ends with it however it ends). The target is resolved here with a couple of quick
//! `git rev-parse` calls, so the instructions can name exactly what to look at.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};

/// The commands as `available_commands_update` lists them.
pub fn announced() -> Vec<Value> {
    vec![
        json!({
            "name": "init",
            "description": "Explore the project and write or improve its AGENTS.md",
            "input": {"hint": "focus (optional)"},
        }),
        json!({
            "name": "goal",
            "description": "Keep working toward a goal until it is done: /goal <text>, or pause, resume, stop",
            "input": {"hint": "goal | pause | resume | stop"},
        }),
        json!({
            "name": "review",
            "description": "Review changes without editing files: uncommitted ones, a branch's or a commit's",
            "input": {"hint": "target (optional)"},
        }),
    ]
}

/// What follows `/<name>` when `text` is that command, trimmed; `None` for any other message.
pub fn argument<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let rest = text.trim().strip_prefix('/')?.strip_prefix(name)?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim())
}

/// The message `/init [focus]` stands for. `place` is where `AGENTS.md` goes: the repository's root, or the
/// working folder outside a repository.
pub fn init_prompt(place: &Path, focus: &str) -> String {
    let mut text = format!(
        "Create or improve the AGENTS.md file for this project: the instructions a coding agent reads before it \
works here.

First explore the project: how to build, test, lint, format and run it (package manifests, Makefiles, CI \
workflows, scripts, the README), how the code is laid out, its conventions (style, naming, error handling, tests, \
commit messages), and what an agent must know to work safely here (generated files, things not to touch, required \
environment, slow or dangerous commands).

Then write {}.
- If an AGENTS.md is already there, improve it: keep what is still true, correct what is not, add what is \
missing. Do not overwrite it blindly.
- If other instruction files for agents exist (CLAUDE.md, .cursorrules, .cursor/rules/, \
.github/copilot-instructions.md, .windsurfrules, GEMINI.md), take what they say into account. A folder's \
AGENTS.md is read instead of its CLAUDE.md, so carry over what a CLAUDE.md beside it says that still applies.
- Keep it concise, under about 200 lines: facts an agent could not guess, with exact commands. No generic advice, \
no filler, no list of every file.
- Use short sections, such as commands, layout, conventions and pitfalls.

When you are done, say briefly what you wrote or changed.",
        place.join("AGENTS.md").display()
    );
    if !focus.is_empty() {
        text.push_str(&format!("\n\nThe user adds: {focus}"));
    }
    text
}

/// What `/review` looks at.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// The working tree's changes against HEAD: staged, unstaged and untracked.
    Uncommitted,
    /// What HEAD has that `branch` does not: the changes since `base`, where HEAD left it.
    Branch { name: String, base: String },
    /// One commit, as the user named it and as git resolved it.
    Commit { name: String, sha: String },
    /// The folder is not in a git repository, so there is no diff; only the user's words say what to look at.
    NoRepository,
}

/// A resolved `/review [target] [focus]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Review {
    pub target: Target,
    /// What the user asked to look at besides the target; empty when nothing.
    pub focus: String,
}

/// How long one of the quick `git` calls may take.
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// `git` run in `cwd` with `args`, its output trimmed; `None` when it failed, could not run or took too long.
/// Optional locks are off, so asking does not write the index of the repository being reviewed.
async fn git(cwd: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Reads `/review`'s argument: a first word naming a branch or a commit is the target and the rest is focus;
/// otherwise all of it is focus and the uncommitted changes are reviewed. A branch is looked for first, so a
/// branch named like a hash means the branch. A word starting with `-` is never given to git, which would take it
/// for an option.
pub async fn resolve_review(cwd: &Path, arg: &str) -> Review {
    let arg = arg.trim();
    if git(cwd, &["rev-parse", "--is-inside-work-tree"])
        .await
        .as_deref()
        != Some("true")
    {
        return Review {
            target: Target::NoRepository,
            focus: arg.to_string(),
        };
    }
    let (word, rest) = arg
        .split_once(char::is_whitespace)
        .map_or((arg, ""), |(w, r)| (w, r.trim()));
    if !word.is_empty() && !word.starts_with('-') {
        for full in [format!("refs/heads/{word}"), format!("refs/remotes/{word}")] {
            let reference = format!("{full}^{{commit}}");
            if git(cwd, &["rev-parse", "--verify", "--quiet", &reference])
                .await
                .is_some()
            {
                // Without a common commit the whole difference between the two is what HEAD brings.
                let base = git(cwd, &["merge-base", "HEAD", &full])
                    .await
                    .unwrap_or_else(|| word.to_string());
                return Review {
                    target: Target::Branch {
                        name: word.to_string(),
                        base,
                    },
                    focus: rest.to_string(),
                };
            }
        }
        let commit = format!("{word}^{{commit}}");
        if let Some(sha) = git(cwd, &["rev-parse", "--verify", "--quiet", &commit]).await {
            return Review {
                target: Target::Commit {
                    name: word.to_string(),
                    sha,
                },
                focus: rest.to_string(),
            };
        }
    }
    Review {
        target: Target::Uncommitted,
        focus: arg.to_string(),
    }
}

/// The message a resolved `/review` stands for: what to look at and the git commands that show it, that nothing
/// may be changed, and how to report.
pub fn review_prompt(review: &Review) -> String {
    let (what, how) = match &review.target {
        Target::Uncommitted => (
            "the uncommitted changes in the working tree: staged, unstaged and untracked files.".to_string(),
            "`git status --short` and `git diff HEAD` (staged and unstaged together; in a repository without \
             commits, `git diff --cached` and `git diff`), and read the untracked files that \
             `git ls-files --others --exclude-standard` lists."
                .to_string(),
        ),
        Target::Branch { name, base } => (
            format!(
                "the changes the current branch (HEAD) makes since it left `{name}`: from their merge-base \
                 {base} to HEAD. Uncommitted changes are not part of it."
            ),
            format!("`git log --oneline {base}..HEAD` and `git diff {base} HEAD`."),
        ),
        Target::Commit { name, sha } => (
            format!("the commit `{name}` ({sha})."),
            format!("`git show --stat {sha}` and `git show {sha}`."),
        ),
        Target::NoRepository => (
            "what the user names below. The working folder is not in a git repository, so there is no diff to \
             read; review the files and code the user points to."
                .to_string(),
            "reading the files.".to_string(),
        ),
    };
    let mut text = format!(
        "Review code changes. This turn is a review only: read files and run commands that only read, but do not \
change anything. Editing and writing files are refused for this turn, and a command that does more than read is \
asked about.

What to review: {what}
See it with {how}
Read enough of the code around each change to be sure of what you report.

Report findings first, the most serious first: bugs, security problems, regressions and missing or broken tests, \
then smaller problems worth fixing. For each give the place as path:line, what is wrong, why it matters, and how \
to show it (a test, an input or steps) or fix it. Say how sure you are when you are not. Leave out style \
preferences and praise. If nothing should block merging, say so explicitly, in a line of its own: \"No blocking \
issues found.\", then list any minor notes."
    );
    if !review.focus.is_empty() {
        text.push_str(&format!("\n\nThe user asks to focus on: {}", review.focus));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_its_own_word_at_the_start() {
        assert_eq!(argument("/init", "init"), Some(""));
        assert_eq!(argument("  /init  the tests \n", "init"), Some("the tests"));
        assert_eq!(argument("/review main", "review"), Some("main"));
        assert_eq!(argument("/initialize", "init"), None);
        assert_eq!(argument("please /init", "init"), None);
        assert_eq!(argument("init", "init"), None);
    }

    #[test]
    fn the_init_prompt_names_the_file_and_adds_the_users_words() {
        let text = init_prompt(Path::new("/repo"), "");
        // Joined as the prompt joins it: on Windows the separator it adds is `\`, not `/`.
        assert!(text.contains(&format!(
            "Then write {}.",
            Path::new("/repo").join("AGENTS.md").display()
        )));
        assert!(text.contains("CLAUDE.md"));
        assert!(text.contains("Do not overwrite it blindly"));
        assert!(!text.contains("The user adds"));
        let text = init_prompt(Path::new("/repo"), "the release steps");
        assert!(text.ends_with("The user adds: the release steps"));
    }

    #[test]
    fn the_review_prompt_says_what_to_look_at_and_how() {
        let uncommitted = review_prompt(&Review {
            target: Target::Uncommitted,
            focus: String::new(),
        });
        assert!(uncommitted.contains("staged, unstaged and untracked"));
        assert!(uncommitted.contains("`git diff HEAD`"));
        assert!(uncommitted.contains("No blocking issues found."));
        assert!(uncommitted.contains("path:line"));
        assert!(!uncommitted.contains("focus on"));
        let branch = review_prompt(&Review {
            target: Target::Branch {
                name: "main".into(),
                base: "abc123".into(),
            },
            focus: "error handling".into(),
        });
        assert!(branch.contains("since it left `main`"));
        assert!(branch.contains("`git diff abc123 HEAD`"));
        assert!(branch.ends_with("The user asks to focus on: error handling"));
        let commit = review_prompt(&Review {
            target: Target::Commit {
                name: "HEAD~1".into(),
                sha: "def456".into(),
            },
            focus: String::new(),
        });
        assert!(commit.contains("the commit `HEAD~1` (def456)"));
        assert!(commit.contains("`git show def456`"));
    }

    /// Set to skip the tests that need git where it is not installed.
    fn have_git() -> bool {
        std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn run(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    #[tokio::test]
    async fn a_review_target_is_a_branch_a_commit_or_else_focus() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let outside = resolve_review(repo, "look at parsing").await;
        assert_eq!(outside.target, Target::NoRepository);
        assert_eq!(outside.focus, "look at parsing");

        run(repo, &["init", "-q", "-b", "trunk"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        run(repo, &["add", "."]);
        run(repo, &["commit", "-q", "-m", "first"]);
        run(repo, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        run(repo, &["commit", "-q", "-am", "second"]);
        let repo = std::fs::canonicalize(repo).unwrap();
        let first = git(&repo, &["rev-parse", "trunk"]).await.unwrap();
        let second = git(&repo, &["rev-parse", "HEAD"]).await.unwrap();

        let none = resolve_review(&repo, "").await;
        assert_eq!(none.target, Target::Uncommitted);
        assert_eq!(none.focus, "");
        let branch = resolve_review(&repo, "trunk  the error paths").await;
        assert_eq!(
            branch.target,
            Target::Branch {
                name: "trunk".into(),
                base: first.clone()
            }
        );
        assert_eq!(branch.focus, "the error paths");
        let commit = resolve_review(&repo, "HEAD").await;
        assert_eq!(
            commit.target,
            Target::Commit {
                name: "HEAD".into(),
                sha: second
            }
        );
        let words = resolve_review(&repo, "security of the parser").await;
        assert_eq!(words.target, Target::Uncommitted);
        assert_eq!(words.focus, "security of the parser");
        // Taken as an option by git, so never given to it.
        let dashed = resolve_review(&repo, "--output=/tmp/x").await;
        assert_eq!(dashed.target, Target::Uncommitted);
    }
}
