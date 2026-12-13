//! Ending a chat's worktree: its work merged into the base, its branch kept without the folder, or both thrown
//! away. Nothing here commits for the chat: what its agent left uncommitted is the agent's to commit, with a
//! message that says what the work was, so a merge waits for it.

use std::path::Path;

use crate::git::git;
use crate::{find, unlink, Info};

/// Where a chat's worktree stands.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub info: Info,
    /// Files changed and not committed, as `git status --porcelain` lists them.
    pub uncommitted: Vec<String>,
    /// Commits on its branch that the base lacks.
    pub ahead: usize,
    /// Commits on the base since the worktree's work started from it.
    pub behind: usize,
}

impl State {
    /// Nothing to bring back: no commits of its own and nothing uncommitted.
    pub fn unchanged(&self) -> bool {
        self.ahead == 0 && self.uncommitted.is_empty()
    }
}

/// Why a merge did not happen. The worktree is as it was in each case.
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// Not a worktree Codezal made for a chat.
    NotOurs,
    /// Changes not committed yet, by file.
    Uncommitted(Vec<String>),
    /// Its commits do not go onto the base without conflicts; the rebase was undone.
    Conflict(String),
    /// The checkout the base is out in would not take them, as when its own uncommitted changes touch the same
    /// files.
    BaseRefused(String),
    /// Git failed otherwise.
    Failed(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NotOurs => write!(f, "this folder is not a chat's worktree"),
            Refused::Uncommitted(files) => {
                write!(f, "{} changed files are not committed yet", files.len())
            }
            Refused::Conflict(why) => write!(f, "the work conflicts with the base: {why}"),
            Refused::BaseRefused(why) => {
                write!(f, "the base's checkout did not take the work: {why}")
            }
            Refused::Failed(why) => write!(f, "{why}"),
        }
    }
}

fn count(dir: &Path, range: &str) -> Result<usize, String> {
    git(dir, &["rev-list", "--count", range]).map(|n| n.trim().parse().unwrap_or(0))
}

/// Where the chat worktree `dir` is in stands; `None` when it is not one Codezal made.
pub fn state(dir: &Path) -> Option<State> {
    let info = find(dir)?;
    let uncommitted = git(&info.root, &["status", "--porcelain"])
        .ok()?
        .lines()
        .map(|l| l.get(3..).unwrap_or(l).to_string())
        .collect();
    let ahead = count(&info.root, &format!("{}..HEAD", info.base)).ok()?;
    let behind = count(&info.root, &format!("HEAD..{}", info.base)).unwrap_or(0);
    Some(State {
        info,
        uncommitted,
        ahead,
        behind,
    })
}

/// The checkout branch `branch` is out in, if any, from `git worktree list --porcelain`.
fn checked_out(project: &Path, branch: &str) -> Option<std::path::PathBuf> {
    let list = git(project, &["worktree", "list", "--porcelain"]).ok()?;
    let want = format!("branch refs/heads/{branch}");
    let mut path = None;
    for line in list.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(std::path::PathBuf::from(p));
        } else if line == want {
            return path;
        }
    }
    None
}

/// What becomes of a worktree's branch when the worktree is taken down.
#[derive(Clone, Copy, PartialEq)]
enum Branch {
    Keep,
    /// Deleted, once its commits are all in the base, whichever branch the main checkout is on.
    Merged,
    /// Deleted with what it holds.
    Drop,
}

/// Takes worktree `info` down, its links first so nothing they point to is reached, `force` taking what is not
/// committed with it; then its branch as `branch` says.
fn remove(info: &Info, force: bool, branch: Branch) -> Result<(), String> {
    if branch == Branch::Merged {
        git(
            &info.project,
            &["merge-base", "--is-ancestor", &info.branch, &info.base],
        )
        .map_err(|_| format!("{} is not all in {}", info.branch, info.base))?;
    }
    unlink(&info.project, &info.root);
    let shown = info.root.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&shown);
    git(&info.project, &args)?;
    if branch != Branch::Keep {
        // `-d` would weigh the branch against whatever the main checkout is on, not the base it went into.
        git(&info.project, &["branch", "-D", &info.branch])?;
    }
    Ok(())
}

/// Brings the work of the chat worktree `dir` is in back to its base: its commits rebased onto the base, the base
/// fast-forwarded to them, then the worktree and its branch removed. The number of commits brought back.
pub fn merge(dir: &Path) -> Result<usize, Refused> {
    let st = state(dir).ok_or(Refused::NotOurs)?;
    if !st.uncommitted.is_empty() {
        return Err(Refused::Uncommitted(st.uncommitted));
    }
    let Info {
        root,
        project,
        branch,
        base,
    } = &st.info;
    if st.ahead > 0 {
        if st.behind > 0 {
            if let Err(why) = git(root, &["rebase", "-q", base]) {
                let _ = git(root, &["rebase", "--abort"]);
                return Err(Refused::Conflict(why));
            }
        }
        match checked_out(project, base) {
            Some(out) => {
                git(&out, &["merge", "--ff-only", "-q", branch]).map_err(Refused::BaseRefused)?;
            }
            // The base is out nowhere: its ref is moved, and only from where it was, so nothing that came since
            // is lost.
            None => {
                let old = git(project, &["rev-parse", &format!("refs/heads/{base}")])
                    .map_err(Refused::Failed)?;
                let new = git(root, &["rev-parse", "HEAD"]).map_err(Refused::Failed)?;
                git(
                    project,
                    &["update-ref", &format!("refs/heads/{base}"), &new, &old],
                )
                .map_err(Refused::Failed)?;
            }
        }
    }
    remove(&st.info, false, Branch::Merged).map_err(Refused::Failed)?;
    Ok(st.ahead)
}

/// Removes the worktree `dir` is in and keeps its branch, to be merged or looked at later; refused while changes
/// are not committed, which would be lost. The branch kept.
pub fn set_aside(dir: &Path) -> Result<String, Refused> {
    let st = state(dir).ok_or(Refused::NotOurs)?;
    if !st.uncommitted.is_empty() {
        return Err(Refused::Uncommitted(st.uncommitted));
    }
    remove(&st.info, false, Branch::Keep).map_err(Refused::Failed)?;
    Ok(st.info.branch)
}

/// Throws away the worktree `dir` is in and its branch, with what was not merged.
pub fn discard(dir: &Path) -> Result<(), String> {
    let info = find(dir).ok_or_else(|| Refused::NotOurs.to_string())?;
    remove(&info, true, Branch::Drop)
}

/// Removes the worktree `dir` is in with its branch when it changed nothing; whether it was removed.
pub fn tidy(dir: &Path) -> bool {
    match state(dir) {
        Some(st) if st.unchanged() => remove(&st.info, false, Branch::Merged).is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::make;
    use crate::tests::{repo, run};

    fn commit(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
        run(dir, &["add", "."]);
        run(dir, &["commit", "-qm", file]);
    }

    fn branches(root: &Path) -> String {
        run(root, &["branch", "--list", "codezal/*"])
    }

    #[test]
    fn an_unchanged_worktree_is_tidied_away_with_its_branch() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        assert!(state(&made.dir).unwrap().unchanged());
        assert!(tidy(&made.dir));
        assert!(!made.root.exists());
        assert_eq!(branches(&root), "");
    }

    #[test]
    fn a_changed_worktree_is_not_tidied() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        std::fs::write(made.root.join("new.txt"), "x").unwrap();
        assert!(!tidy(&made.dir));
        assert!(made.root.exists());
    }

    #[test]
    fn merged_work_lands_on_the_base_and_the_worktree_goes() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        commit(&made.root, "new.txt", "work\n");
        let st = state(&made.dir).unwrap();
        assert_eq!((st.ahead, st.behind), (1, 0));
        assert_eq!(merge(&made.dir), Ok(1));
        assert_eq!(
            std::fs::read_to_string(root.join("new.txt")).unwrap(),
            "work\n"
        );
        assert!(!made.root.exists());
        assert_eq!(branches(&root), "");
        assert_eq!(run(&root, &["log", "--oneline"]).lines().count(), 2);
    }

    #[test]
    fn work_goes_on_top_of_what_the_base_got_since() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        commit(&made.root, "new.txt", "work\n");
        commit(&root, "other.txt", "meanwhile\n");
        assert_eq!(merge(&made.dir), Ok(1));
        let log = run(&root, &["log", "--format=%s"]);
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            ["new.txt", "other.txt", "start"]
        );
    }

    #[test]
    fn uncommitted_work_waits_for_a_commit() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        std::fs::write(made.root.join("a.txt"), "edited\n").unwrap();
        assert_eq!(
            merge(&made.dir),
            Err(Refused::Uncommitted(vec!["a.txt".into()]))
        );
        assert!(made.root.exists());
    }

    #[test]
    fn a_conflict_undoes_the_rebase_and_keeps_the_worktree() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        commit(&made.root, "a.txt", "theirs\n");
        commit(&root, "a.txt", "mine\n");
        assert!(matches!(merge(&made.dir), Err(Refused::Conflict(_))));
        assert!(made.root.exists());
        assert_eq!(run(&made.root, &["status", "--porcelain"]), "");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "mine\n"
        );
    }

    #[test]
    fn the_base_s_own_changes_to_the_same_file_refuse_the_merge() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        commit(&made.root, "a.txt", "theirs\n");
        std::fs::write(root.join("a.txt"), "typing\n").unwrap();
        assert!(matches!(merge(&made.dir), Err(Refused::BaseRefused(_))));
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "typing\n"
        );
        assert!(made.root.exists());
    }

    #[test]
    fn a_base_out_nowhere_has_its_ref_moved() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        commit(&made.root, "new.txt", "work\n");
        run(&root, &["checkout", "-q", "-b", "elsewhere"]);
        assert_eq!(merge(&made.dir), Ok(1));
        assert_eq!(run(&root, &["log", "-1", "--format=%s", "main"]), "new.txt");
    }

    #[test]
    fn set_aside_keeps_the_branch_and_discard_drops_everything() {
        let (_t, root) = repo();
        let kept = make(&root).unwrap();
        commit(&kept.root, "new.txt", "work\n");
        assert_eq!(set_aside(&kept.dir), Ok(kept.branch.clone()));
        assert!(!kept.root.exists());
        assert!(branches(&root).contains(&kept.branch));

        let thrown = make(&root).unwrap();
        commit(&thrown.root, "x.txt", "x\n");
        std::fs::write(thrown.root.join("y.txt"), "y").unwrap();
        discard(&thrown.dir).unwrap();
        assert!(!thrown.root.exists());
        assert!(!branches(&root).contains(&thrown.branch));
    }

    #[test]
    fn removing_a_worktree_leaves_what_its_links_point_to() {
        let (_t, root) = repo();
        std::fs::create_dir_all(root.join(".codezal")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/keep"), "built").unwrap();
        std::fs::write(root.join(".codezal/worktree-links"), "target\n").unwrap();
        let made = make(&root).unwrap();
        discard(&made.dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("target/keep")).unwrap(),
            "built"
        );
    }
}
