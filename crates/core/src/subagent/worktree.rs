//! A subagent's own git worktree (`isolation: "worktree"`): it works on a copy of the repository on a branch of
//! its own, so its changes do not mix with the person's or with another subagent's until someone brings them over.
//!
//! The worktree is made from the repository's last commit, under `.codezal/worktrees/` at the repository's root,
//! which a `.gitignore` there keeps out of the repository's status and out of the parent's searches. Being inside
//! the project, the parent may read the subagent's changes there without being asked. Nothing is brought over by
//! itself: the answer names the branch and what changed, and the parent merges with its ordinary tools, which ask
//! as the mode says. A worktree whose subagent changed nothing is removed; one with changes stays until it is
//! brought over and removed.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::snapshot::git_command;

/// Where worktrees go, under the repository's root.
const FOLDER: &str = ".codezal/worktrees";
/// The prefix of a subagent's branch.
const BRANCH_PREFIX: &str = "codezal/subagent-";
/// Most changed files named in an answer.
const MOST_FILES: usize = 30;

/// A worktree made for a subagent.
pub(crate) struct Made {
    /// Where the subagent works: the folder in the worktree that matches the parent's.
    pub cwd: PathBuf,
    /// Said to the subagent's parent when the person's own folder had changes the worktree lacks.
    pub note: Option<String>,
}

/// Runs git in `dir`; its output, or what git said went wrong.
async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_command()
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// The root of the repository `dir` is in, as git writes it (links resolved).
async fn root_of(dir: &Path) -> Result<PathBuf, String> {
    git(dir, &["rev-parse", "--show-toplevel"])
        .await
        .map(PathBuf::from)
}

/// Makes a worktree for subagent `id` of a session in `cwd`, on a new branch from the last commit.
pub(crate) async fn make(cwd: &Path, id: &str) -> Result<Made, String> {
    let root = root_of(cwd).await.map_err(|_| {
        "a worktree needs a git repository, and this folder is not in one".to_string()
    })?;
    git(
        &root,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )
    .await
    .map_err(|_| {
        "a worktree needs a commit to start from, and this repository has none yet".to_string()
    })?;
    let short: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect();
    let folder = root.join(FOLDER);
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("cannot make {}: {e}", folder.display()))?;
    // Ignores what is directly in the folder, the worktrees and this file, so neither the repository nor the
    // parent's searches see them. Anchored, it matches nothing inside a worktree: a bare `*` would, and the
    // subagent's own searches, which read the ignore files of the folders above them, would find nothing.
    let ignore = folder.join(".gitignore");
    std::fs::write(&ignore, "/*\n")
        .map_err(|e| format!("cannot write {}: {e}", ignore.display()))?;
    let path = folder.join(&short);
    let branch = format!("{BRANCH_PREFIX}{short}");
    let shown = path.to_string_lossy().into_owned();
    git(
        &root,
        &["worktree", "add", "-q", "-b", &branch, &shown, "HEAD"],
    )
    .await?;
    // The same folder of the copy as the parent's of the repository, as git says it: a path of the folder would
    // not compare with git's on Windows, where one is written `\\?\C:\…` and the other `C:/…`.
    let inner = git(cwd, &["rev-parse", "--show-prefix"])
        .await
        .unwrap_or_default();
    let dirty = !git(&root, &["status", "--porcelain"])
        .await
        .unwrap_or_default()
        .is_empty();
    Ok(Made {
        cwd: inner
            .split('/')
            .filter(|c| !c.is_empty())
            .fold(path, |p, c| p.join(c)),
        note: dirty.then(|| {
            "Your folder has changes not committed yet; the worktree was made from the last commit and has none \
             of them."
                .to_string()
        }),
    })
}

/// What became of a subagent's worktree after its run, for its answer: removed when it changed nothing, else
/// where its changes are and how to bring them over. `None` when the subagent does not work in a worktree.
pub(crate) async fn after_run(parent_cwd: &Path, child_cwd: &Path) -> Option<String> {
    let root = root_of(child_cwd).await.ok()?;
    if !root.to_string_lossy().contains(FOLDER) {
        return None;
    }
    let branch = git(&root, &["symbolic-ref", "--short", "HEAD"])
        .await
        .ok()?;
    let shown = root.to_string_lossy().into_owned();
    let base = git(parent_cwd, &["merge-base", "HEAD", &branch]).await.ok();
    let uncommitted = git(&root, &["status", "--porcelain"])
        .await
        .unwrap_or_default();
    let committed = match &base {
        Some(base) => git(&root, &["diff", "--name-only", &format!("{base}..HEAD")])
            .await
            .unwrap_or_default(),
        None => String::new(),
    };
    if uncommitted.is_empty() && committed.is_empty() {
        let removed = git(parent_cwd, &["worktree", "remove", &shown])
            .await
            .is_ok()
            && git(parent_cwd, &["branch", "-d", &branch]).await.is_ok();
        return Some(if removed {
            "It changed nothing, so its worktree was removed; a follow-up needs a new subagent."
                .to_string()
        } else {
            format!(
                "It changed nothing. Its worktree {shown} (branch {branch}) could not be removed."
            )
        });
    }
    let mut files: Vec<String> = committed.lines().map(str::to_string).collect();
    for line in uncommitted.lines() {
        // `XY path`, or `XY old -> new` for a rename.
        let path = line
            .get(3..)
            .unwrap_or("")
            .rsplit(" -> ")
            .next()
            .unwrap_or("");
        if !path.is_empty() && !files.iter().any(|f| f == path) {
            files.push(path.to_string());
        }
    }
    let count = files.len();
    let mut listed = files
        .into_iter()
        .take(MOST_FILES)
        .collect::<Vec<_>>()
        .join(", ");
    if count > MOST_FILES {
        listed.push_str(&format!(" and {} more", count - MOST_FILES));
    }
    let commit_first = if uncommitted.is_empty() {
        String::new()
    } else {
        format!("commit what is not committed there (`git -C {shown} add -A && git -C {shown} commit`), then ")
    };
    Some(format!(
        "Its changes are in the worktree {shown} on branch {branch}, not in your folder ({count} files: {listed}). \
         Look at them there; to bring them over, {commit_first}`git merge {branch}`. Once they are over or not \
         wanted: `git worktree remove --force {shown}` and `git branch -D {branch}`. A follow-up with its \
         session_id works in the same worktree."
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "{}",
            String::from_utf8_lossy(&ok.stderr)
        );
    }

    fn repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        run(&root, &["init", "-q"]);
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.txt"), "a\n").unwrap();
        run(&root, &["add", "-A"]);
        run(&root, &["commit", "-q", "-m", "first"]);
        (dir, root)
    }

    #[tokio::test]
    async fn an_unchanged_worktree_is_removed_with_its_branch() {
        let (_d, root) = repo();
        let made = make(&root.join("src"), "1234abcd-ef").await.unwrap();
        assert!(
            made.cwd.ends_with(Path::new("1234abcd").join("src")),
            "{}",
            made.cwd.display()
        );
        assert!(made.cwd.join("a.txt").exists());
        assert!(made.note.is_none());
        // The repository does not see the worktrees.
        let status = git(&root, &["status", "--porcelain"]).await.unwrap();
        assert!(status.is_empty(), "{status}");
        let said = after_run(&root.join("src"), &made.cwd).await.unwrap();
        assert!(said.contains("removed"), "{said}");
        assert!(!root.join(".codezal/worktrees/1234abcd").exists());
        let branches = git(&root, &["branch", "--list", "codezal/*"])
            .await
            .unwrap();
        assert!(branches.is_empty(), "{branches}");
    }

    #[tokio::test]
    async fn changes_stay_in_the_worktree_and_are_named() {
        let (_d, root) = repo();
        std::fs::write(root.join("src/a.txt"), "the person's\n").unwrap();
        let made = make(&root, "feedbeef").await.unwrap();
        assert!(
            made.note.is_some(),
            "the person's change is not in the copy"
        );
        assert_eq!(
            std::fs::read_to_string(made.cwd.join("src/a.txt")).unwrap(),
            "a\n"
        );
        std::fs::write(made.cwd.join("new.txt"), "n\n").unwrap();
        std::fs::write(made.cwd.join("src/a.txt"), "b\n").unwrap();
        let said = after_run(&root, &made.cwd).await.unwrap();
        assert!(said.contains("codezal/subagent-feedbeef"), "{said}");
        assert!(
            said.contains("new.txt") && said.contains("src/a.txt"),
            "{said}"
        );
        assert!(said.contains("commit what is not committed"), "{said}");
        assert!(made.cwd.join("new.txt").exists(), "kept");
        assert_eq!(
            std::fs::read_to_string(root.join("src/a.txt")).unwrap(),
            "the person's\n"
        );
        // Committed there, it is named as well, and can be merged.
        run(&made.cwd, &["add", "-A"]);
        run(&made.cwd, &["commit", "-q", "-m", "sub"]);
        let said = after_run(&root, &made.cwd).await.unwrap();
        assert!(
            said.contains("new.txt") && !said.contains("commit what"),
            "{said}"
        );
    }

    #[tokio::test]
    async fn a_folder_outside_a_repository_gets_no_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let err = make(dir.path(), "x").await.err().unwrap();
        assert!(err.contains("git repository"), "{err}");
        assert!(after_run(dir.path(), dir.path()).await.is_none());
    }
}
