//! A chat's own git worktree. A new chat in a git repository works on a copy of it, on a branch of its own, so
//! what it changes does not mix with the person's work or another chat's until it is brought back. Codezal makes
//! the worktree before the chat's session opens and gives the agent its folder, so any agent works there without
//! knowing.
//!
//! The worktree goes under `.codezal/worktrees/` in the project's main checkout, which a `.gitignore` there keeps out
//! of the project's status, on branch `codezal/<name>` from the last commit of the branch the chat started on. That
//! branch, the base, is kept in the repository's config (`branch.codezal/<name>.codezalBase`), so whichever front end
//! finishes the chat knows where its work goes. Files git does not keep that the work needs anyway, such as a
//! build folder or an `.env`, are linked in from the main checkout when `.codezal/worktree-links` names them.
//!
//! When the chat is done its work is merged into the base (rebased onto it, then fast-forwarded), its branch kept
//! without the folder, or thrown away; a worktree that changed nothing is removed with its branch.

mod finish;
mod git;
mod setting;

use std::path::{Path, PathBuf};

pub use finish::{discard, merge, set_aside, state, tidy, Refused, State};
pub use setting::Use;

use git::git;

/// Where worktrees go, under the project's main checkout.
pub const FOLDER: &str = ".codezal/worktrees";
/// The prefix of a chat's branch.
pub const BRANCH_PREFIX: &str = "codezal/";
/// The file in the main checkout naming what is linked into every worktree, one path a line.
const LINKS: &str = ".codezal/worktree-links";
/// The config key under the branch's section that names its base.
const BASE_KEY: &str = "codezalbase";

/// A worktree made for a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// Where the chat works: the folder in the worktree that matches the one it was started in.
    pub dir: PathBuf,
    /// The worktree's own root.
    pub root: PathBuf,
    pub branch: String,
    /// The branch its work goes back to.
    pub base: String,
    /// The folder the chat was started in had changes that are not committed, which the worktree lacks.
    pub uncommitted: bool,
}

/// A chat's worktree, as found from a folder in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    /// The worktree's root.
    pub root: PathBuf,
    /// The project's main checkout, where worktrees are made and removed from.
    pub project: PathBuf,
    pub branch: String,
    pub base: String,
}

/// The project a folder belongs to, from its path alone: a folder inside one of Codezal's worktrees counts as the
/// project it was made from. Cheap enough for every row of a list.
///
/// On Windows either separator counts, mixed too: a worktree's path is git's spelling of the project (`C:/p`) with
/// the system's joins after it (`C:/p\.codezal/worktrees\abc`).
pub fn project_of(path: &str) -> &str {
    let separator = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    for (i, c) in path.char_indices() {
        if !separator(c) {
            continue;
        }
        let marked = path
            .get(i + c.len_utf8()..)
            .and_then(|rest| rest.strip_prefix(".codezal"))
            .and_then(|rest| rest.strip_prefix(separator))
            .and_then(|rest| rest.strip_prefix("worktrees"))
            .is_some_and(|rest| rest.starts_with(separator));
        if marked {
            return path.get(..i).unwrap_or(path);
        }
    }
    path
}

/// `path` as it would be in the project a worktree of Codezal's was made from: the worktree's own folder taken out,
/// so `/p/.codezal/worktrees/abc/src/a.rs` is `/p/src/a.rs`. What is keyed by a project's paths, such as its memory
/// or a decision about one of its files, then stays the same for its chats in worktrees.
pub fn in_project(path: &str) -> String {
    let project = project_of(path);
    if project.len() == path.len() {
        return path.to_owned();
    }
    let rest = &path[project.len()..];
    // `rest` is `/.codezal/worktrees/<name>` and what follows the name.
    let after_mark = rest
        .trim_start_matches(['/', '\\'])
        .splitn(4, ['/', '\\'])
        .nth(3)
        .unwrap_or("");
    if after_mark.is_empty() {
        project.to_owned()
    } else {
        // Joined as the project is spelt: Windows takes both, and a path keyed by its text is matched only when
        // spelt the same way, as git's `C:/p/src` and the system's `C:\p\src` are not.
        let separator = if project.contains('/') {
            '/'
        } else if project.contains('\\') {
            '\\'
        } else {
            rest.chars().next().unwrap_or(std::path::MAIN_SEPARATOR)
        };
        format!("{project}{separator}{after_mark}")
    }
}

/// The main checkout of the repository `dir` is in: the folder its shared `.git` folder is in, or the root of
/// `dir`'s own checkout when git keeps it elsewhere.
fn main_checkout(dir: &Path) -> Result<PathBuf, String> {
    let common = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = PathBuf::from(common);
    if common.file_name().is_some_and(|n| n == ".git") {
        if let Some(parent) = common.parent() {
            return Ok(parent.to_path_buf());
        }
    }
    git(dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
}

/// Makes a worktree for a new chat started in `cwd`, on a new branch from the last commit of the branch `cwd` is
/// on. A chat started inside another chat's worktree gets one from the project, on that worktree's base.
pub fn make(cwd: &Path) -> Result<Made, String> {
    let top = git(cwd, &["rev-parse", "--show-toplevel"])
        .map(PathBuf::from)
        .map_err(|_| {
            "a worktree needs a git repository, and this folder is not in one".to_string()
        })?;
    git(&top, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).map_err(|_| {
        "a worktree needs a commit to start from, and this repository has none yet".to_string()
    })?;
    let project = main_checkout(&top)?;
    let prefix = git(cwd, &["rev-parse", "--show-prefix"]).unwrap_or_default();
    // Inside another chat's worktree, the new one starts from that one's base, not from its unfinished work.
    let (from, base) = match find(&top) {
        Some(info) => {
            let from = git(
                &project,
                &["rev-parse", &format!("refs/heads/{}", info.base)],
            )?;
            (from, info.base)
        }
        None => {
            let base = git(&top, &["symbolic-ref", "--short", "-q", "HEAD"]).map_err(|_| {
                "a worktree needs a branch to bring its work back to, and this checkout is on none".to_string()
            })?;
            (git(&top, &["rev-parse", "HEAD"])?, base)
        }
    };
    let uncommitted = !git(&top, &["status", "--porcelain"])?.is_empty();

    let folder = project.join(FOLDER);
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("cannot make {}: {e}", folder.display()))?;
    let ignore = folder.join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "*\n")
            .map_err(|e| format!("cannot write {}: {e}", ignore.display()))?;
    }
    let (name, root) = fresh_name(&folder, &project);
    let branch = format!("{BRANCH_PREFIX}{name}");
    let shown = root.to_string_lossy().into_owned();
    git(
        &project,
        &["worktree", "add", "-q", "-b", &branch, &shown, &from],
    )?;
    if let Err(e) = git(
        &project,
        &["config", &format!("branch.{branch}.{BASE_KEY}"), &base],
    ) {
        // A worktree that cannot say where its work goes would be left with no way back; it is taken down again.
        let _ = git(&project, &["worktree", "remove", "--force", &shown]);
        let _ = git(&project, &["branch", "-D", &branch]);
        return Err(e);
    }
    link(&project, &root);
    let dir = root.join(prefix.trim_end_matches('/'));
    // A folder git does not keep, as an empty or an ignored one, is not in the worktree: the chat would have no
    // folder to work in.
    if !dir.is_dir() {
        let _ = finish::discard(&root);
        return Err(format!(
            "{} is not kept by git, so a worktree would not have it",
            cwd.display()
        ));
    }
    Ok(Made {
        dir,
        root,
        branch,
        base,
        uncommitted,
    })
}

/// A name no worktree or branch of this project has yet: the time, so they sort by when they were made.
fn fresh_name(folder: &Path, project: &Path) -> (String, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut n = (nanos / 1_000_000) as u64;
    loop {
        let name = format!("{n:x}");
        let root = folder.join(&name);
        let taken = root.exists()
            || git(
                project,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{BRANCH_PREFIX}{name}"),
                ],
            )
            .is_ok();
        if !taken {
            return (name, root);
        }
        n += 1;
    }
}

/// The paths `.codezal/worktree-links` names: relative ones inside the project, comments and blanks left out.
fn link_list(project: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(project.join(LINKS)) else {
        return Vec::new();
    };
    text.lines()
        .map(|l| l.trim().trim_matches('/'))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|l| !Path::new(l).is_absolute() && !l.split(['/', '\\']).any(|p| p == ".."))
        .map(str::to_owned)
        .collect()
}

/// Links what `.codezal/worktree-links` names from the main checkout into worktree `root`, where it is missing.
/// Each is also kept out of git's status, in the repository's shared `info/exclude`, which the main checkout reads
/// too: a pattern such as `/target/` in `.gitignore` matches a folder, not a link to one. What cannot be linked is left out; the work goes on without it.
fn link(project: &Path, root: &Path) {
    let paths = link_list(project);
    if paths.is_empty() {
        return;
    }
    let exclude = git(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/exclude",
        ],
    )
    .map(PathBuf::from)
    .ok();
    let mut kept = exclude
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let before = kept.len();
    for p in paths {
        let (from, to) = (project.join(&p), root.join(&p));
        if !from.exists() || to.symlink_metadata().is_ok() {
            continue;
        }
        if let Some(parent) = to.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if symlink(&from, &to).is_err() {
            continue;
        }
        let line = format!("/{p}");
        if !kept.lines().any(|l| l.trim() == line) {
            if !kept.is_empty() && !kept.ends_with('\n') {
                kept.push('\n');
            }
            kept.push_str(&line);
            kept.push('\n');
        }
    }
    if let Some(exclude) = exclude.filter(|_| kept.len() != before) {
        if let Some(parent) = exclude.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(exclude, kept);
    }
}

#[cfg(unix)]
fn symlink(from: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(from, to)
}

#[cfg(windows)]
fn symlink(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::os::windows::fs::symlink_dir(from, to)
    } else {
        std::os::windows::fs::symlink_file(from, to)
    }
}

/// Takes the links [`link`] made out of worktree `root`, so removing the worktree never reaches what they point
/// to.
fn unlink(project: &Path, root: &Path) {
    for p in link_list(project) {
        let to = root.join(&p);
        if to
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            let _ = std::fs::remove_file(&to).or_else(|_| std::fs::remove_dir(&to));
        }
    }
}

/// The chat worktree `dir` is in, if it is in one Codezal made: its branch is a chat's and names its base.
pub fn find(dir: &Path) -> Option<Info> {
    let root = git(dir, &["rev-parse", "--show-toplevel"]).ok()?;
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).ok()?;
    if !branch.starts_with(BRANCH_PREFIX) {
        return None;
    }
    let base = git(dir, &["config", &format!("branch.{branch}.{BASE_KEY}")]).ok()?;
    let project = main_checkout(dir).ok()?;
    let root = PathBuf::from(root);
    (root != project).then_some(Info {
        root,
        project,
        branch,
        base,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn run(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    /// A repository on `main` with one commit; the folder holding it is kept alive by the first value.
    pub(crate) fn repo() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let made = tmp.path().join("p");
        std::fs::create_dir_all(made.join("src")).unwrap();
        run(&made, &["init", "-q", "-b", "main"]);
        // The folder as git writes it, which the worktrees' paths are made from: links resolved, and on Windows a
        // drive path rather than the `\\?\` one `canonicalize` gives, which git cannot make a worktree at.
        let root = PathBuf::from(run(&made, &["rev-parse", "--show-toplevel"]));
        run(&root, &["config", "user.name", "t"]);
        run(&root, &["config", "user.email", "t@example.com"]);
        run(&root, &["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        std::fs::write(root.join("src/b.txt"), "two\n").unwrap();
        run(&root, &["add", "."]);
        run(&root, &["commit", "-q", "-m", "start"]);
        (tmp, root)
    }

    #[test]
    fn a_worktree_starts_from_the_branch_and_remembers_it() {
        let (_t, root) = repo();
        let made = make(&root).unwrap();
        assert!(made.root.starts_with(root.join(FOLDER)));
        assert_eq!(made.dir, made.root);
        assert_eq!(made.base, "main");
        assert!(made.branch.starts_with(BRANCH_PREFIX));
        assert!(!made.uncommitted);
        assert_eq!(
            std::fs::read_to_string(made.root.join("a.txt")).unwrap(),
            "one\n"
        );
        // The project's own status stays clean.
        assert_eq!(run(&root, &["status", "--porcelain"]), "");
        let info = find(&made.dir).unwrap();
        assert_eq!(info.project, root);
        assert_eq!(info.base, "main");
        assert_eq!(info.branch, made.branch);
        assert_eq!(
            project_of(&made.dir.to_string_lossy()),
            root.to_string_lossy()
        );
    }

    #[test]
    fn a_chat_started_in_a_subfolder_works_in_the_same_subfolder() {
        let (_t, root) = repo();
        let made = make(&root.join("src")).unwrap();
        assert_eq!(made.dir, made.root.join("src"));
    }

    #[test]
    fn uncommitted_changes_are_said_since_the_worktree_lacks_them() {
        let (_t, root) = repo();
        std::fs::write(root.join("a.txt"), "changed\n").unwrap();
        let made = make(&root).unwrap();
        assert!(made.uncommitted);
        assert_eq!(
            std::fs::read_to_string(made.root.join("a.txt")).unwrap(),
            "one\n"
        );
    }

    #[test]
    fn a_chat_started_in_a_worktree_gets_its_own_from_the_project() {
        let (_t, root) = repo();
        let first = make(&root).unwrap();
        std::fs::write(first.root.join("a.txt"), "half done\n").unwrap();
        run(&first.root, &["commit", "-qam", "half"]);
        let second = make(&first.root).unwrap();
        assert!(second.root.starts_with(root.join(FOLDER)));
        assert_eq!(second.base, "main");
        assert_eq!(
            std::fs::read_to_string(second.root.join("a.txt")).unwrap(),
            "one\n"
        );
    }

    #[test]
    fn no_worktree_outside_a_repository_or_before_a_commit_or_off_a_branch() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(make(tmp.path()).unwrap_err().contains("not in one"));
        run(tmp.path(), &["init", "-q"]);
        assert!(make(tmp.path()).unwrap_err().contains("no"));
        let (_t, root) = repo();
        let head = run(&root, &["rev-parse", "HEAD"]);
        run(&root, &["checkout", "-q", &head]);
        assert!(make(&root).unwrap_err().contains("on none"));
    }

    #[test]
    fn a_folder_git_does_not_keep_gets_no_worktree() {
        let (_t, root) = repo();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        assert!(make(&root.join("empty"))
            .unwrap_err()
            .contains("not kept by git"));
        assert_eq!(run(&root, &["worktree", "list"]).lines().count(), 1);
        assert_eq!(run(&root, &["branch", "--list", "codezal/*"]), "");
    }

    #[test]
    fn a_path_keeps_its_own_separators() {
        // A backslash marks a worktree only on Windows.
        #[cfg(windows)]
        assert_eq!(
            in_project(r"C:\p\.codezal\worktrees\abc\src\a.rs"),
            r"C:\p\src\a.rs"
        );
        assert_eq!(
            in_project("C:/p/.codezal/worktrees/abc/src/a.rs"),
            "C:/p/src/a.rs"
        );
        // Git's spelling of the project with the system's joins after it, as a worktree's path is on Windows.
        #[cfg(windows)]
        assert_eq!(
            in_project(r"C:/p\.codezal/worktrees\abc\src\a.rs"),
            "C:/p/src\\a.rs"
        );
    }

    #[test]
    fn only_the_whole_mark_makes_a_worktree() {
        assert_eq!(project_of("/p/.codezal/worktrees/abc"), "/p");
        assert_eq!(
            project_of("/p/x.codezal/worktrees/abc"),
            "/p/x.codezal/worktrees/abc"
        );
        assert_eq!(
            project_of("/p/.codezal/worktreesx/abc"),
            "/p/.codezal/worktreesx/abc"
        );
        assert_eq!(project_of("/p/.codezal/worktrees"), "/p/.codezal/worktrees");
    }

    #[test]
    fn a_path_in_a_worktree_maps_to_the_project() {
        assert_eq!(in_project("/p/.codezal/worktrees/abc"), "/p");
        assert_eq!(
            in_project("/p/.codezal/worktrees/abc/src/a.rs"),
            "/p/src/a.rs"
        );
        assert_eq!(in_project("/p/src"), "/p/src");
    }

    #[test]
    fn named_files_are_linked_in_and_kept_out_of_status() {
        let (_t, root) = repo();
        std::fs::write(root.join(".gitignore"), "/target/\n.env\n/.codezal/\n").unwrap();
        run(&root, &["add", ".gitignore"]);
        run(&root, &["commit", "-qm", "ignore"]);
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::write(root.join("target/debug/x"), "built").unwrap();
        std::fs::write(root.join(".env"), "KEY=1").unwrap();
        std::fs::create_dir_all(root.join(".codezal")).unwrap();
        std::fs::write(
            root.join(".codezal/worktree-links"),
            "# shared\ntarget/\n.env\nmissing\n../outside\n",
        )
        .unwrap();
        let made = make(&root).unwrap();
        assert_eq!(
            std::fs::read_to_string(made.root.join("target/debug/x")).unwrap(),
            "built"
        );
        assert_eq!(
            std::fs::read_to_string(made.root.join(".env")).unwrap(),
            "KEY=1"
        );
        assert!(!made.root.join("missing").exists());
        assert_eq!(run(&made.root, &["status", "--porcelain"]), "");
    }

    #[test]
    fn only_codezal_s_worktrees_are_found() {
        let (_t, root) = repo();
        assert_eq!(find(&root), None);
        let other = root.parent().unwrap().join("other");
        run(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "mine",
                other.to_str().unwrap(),
            ],
        );
        assert_eq!(find(&other), None);
    }
}
