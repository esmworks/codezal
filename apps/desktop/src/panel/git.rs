//! What git says about the folder: its branch, every change against the last commit as one patch, the files it
//! does not track yet, and putting a file back. These run on the panel's threads, never on the window's.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

/// The tree of an empty repository, to diff against before the first commit.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// The most of an untracked file read for its diff; a larger one shows as a file without lines.
const UNTRACKED_MAX: u64 = 200 * 1024;

/// The folder's changes as git sees them.
#[derive(Debug, Default)]
pub struct Scan {
    /// The folder is inside a git repository.
    pub git: bool,
    pub branch: String,
    /// Every tracked change against the last commit, as `git diff` writes it.
    pub patch: String,
    /// Files git does not track, with their text (empty for a binary or too large one).
    pub untracked: Vec<(String, String)>,
}

fn git(cwd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn scan(cwd: &str) -> Scan {
    if git(cwd, &["rev-parse", "--is-inside-work-tree"]).is_none() {
        return Scan::default();
    }
    let branch = git(cwd, &["branch", "--show-current"])
        .map(|b| b.trim().to_owned())
        .filter(|b| !b.is_empty())
        .or_else(|| git(cwd, &["rev-parse", "--short", "HEAD"]).map(|h| h.trim().to_owned()))
        .unwrap_or_default();
    let base = if git(cwd, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_some() {
        "HEAD"
    } else {
        EMPTY_TREE
    };
    let patch = git(
        cwd,
        &[
            "diff",
            base,
            "--no-color",
            "--no-ext-diff",
            "-M",
            "--relative",
        ],
    )
    .unwrap_or_default();
    let untracked = git(cwd, &["ls-files", "--others", "--exclude-standard", "-z"])
        .unwrap_or_default()
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(|p| (p.to_owned(), small_text(&Path::new(cwd).join(p))))
        .collect();
    Scan {
        git: true,
        branch,
        patch,
        untracked,
    }
}

/// A file's text when it is small and not binary, else nothing.
fn small_text(path: &Path) -> String {
    let small = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= UNTRACKED_MAX);
    if !small {
        return String::new();
    }
    std::fs::read(path)
        .ok()
        .filter(|b| !b.contains(&0))
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_default()
}

/// Each changed file's one-letter mark, as `git status --short` gives it: M, A, D, R, or ? for untracked.
pub fn marks(cwd: &str) -> HashMap<String, char> {
    let out = git(
        cwd,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .unwrap_or_default();
    let mut marks = HashMap::new();
    let mut parts = out.split('\0');
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        let (code, path) = entry.split_at(3);
        let mut code = code.chars();
        let (Some(first), Some(second)) = (code.next(), code.next()) else {
            continue;
        };
        let mark = match (first, second) {
            ('?', _) => '?',
            ('R', _) | (_, 'R') => {
                // A rename names the old path next; it has no row of its own.
                parts.next();
                'R'
            }
            ('A', _) => 'A',
            ('D', _) | (_, 'D') => 'D',
            _ => 'M',
        };
        marks.insert(path.to_owned(), mark);
    }
    marks
}

/// Puts `path` back as the last commit has it, or removes it when git never tracked it. `None` puts every change
/// back and removes every untracked file.
pub fn discard(cwd: &str, paths: &[String]) -> Result<(), String> {
    let run = |args: &[&str]| -> Result<(), String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    };
    // No paths is the whole folder, and only it: the panel lists what lies under the window's folder, so a
    // folder inside a larger repository keeps the changes around it.
    let all = [".".to_owned()];
    let paths = if paths.is_empty() { &all[..] } else { paths };
    let (tracked, untracked): (Vec<&str>, Vec<&str>) =
        paths.iter().map(String::as_str).partition(|p| {
            *p == "."
                || git(cwd, &["ls-files", "--error-unmatch", "--", p]).is_some()
                || git(cwd, &["cat-file", "-e", &format!("HEAD:./{p}")]).is_some()
        });
    if !tracked.is_empty() {
        // From HEAD, so a file only staged goes too, and a rename's old name comes back.
        let mut args = vec!["restore", "--source=HEAD", "--staged", "--worktree", "--"];
        args.extend(&tracked);
        run(&args)?;
    }
    let clean: Vec<&str> = if paths.first().is_some_and(|p| p == ".") {
        vec!["."]
    } else {
        untracked
    };
    if !clean.is_empty() {
        let mut args = vec!["clean", "-fd", "--"];
        args.extend(&clean);
        run(&args)?;
    }
    Ok(())
}

/// Commits everything under `cwd` (the changes the panel lists, new files too) with `message`; the new commit's
/// short id, or why git refused.
pub fn commit(cwd: &str, message: &str) -> Result<String, String> {
    let run = |args: &[&str]| -> Result<String, String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            let msg = if err.is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            } else {
                err
            };
            Err(msg)
        }
    };
    run(&["add", "-A", "--", "."])?;
    // Only the folder: what is staged elsewhere in a larger repository stays staged and out of this commit.
    run(&["commit", "-q", "-m", message, "--", "."])?;
    run(&["rev-parse", "--short", "HEAD"])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> tempdir::Dir {
        let d = tempdir::Dir::new();
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "t@t"],
            &["config", "user.name", "t"],
        ] {
            git(d.path(), args).unwrap();
        }
        std::fs::write(Path::new(d.path()).join("a.txt"), "one\n").unwrap();
        git(d.path(), &["add", "."]).unwrap();
        git(d.path(), &["commit", "-qm", "first"]).unwrap();
        d
    }

    /// A folder of its own for one test, removed when the test ends.
    mod tempdir {
        pub struct Dir(std::path::PathBuf);
        impl Dir {
            pub fn new() -> Dir {
                let p = std::env::temp_dir().join(format!(
                    "czd-git-{}-{:?}",
                    std::process::id(),
                    std::thread::current().id()
                ));
                let _ = std::fs::remove_dir_all(&p);
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
            pub fn path(&self) -> &str {
                self.0.to_str().unwrap()
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn a_change_and_a_new_file_are_both_seen_and_both_put_back() {
        let d = repo();
        std::fs::write(Path::new(d.path()).join("a.txt"), "two\n").unwrap();
        std::fs::write(Path::new(d.path()).join("b.txt"), "new\n").unwrap();
        let s = scan(d.path());
        assert!(s.git);
        assert!(s.patch.contains("-one") && s.patch.contains("+two"));
        assert_eq!(s.untracked, [("b.txt".to_owned(), "new\n".to_owned())]);
        assert_eq!(marks(d.path()).get("b.txt"), Some(&'?'));

        discard(d.path(), &["a.txt".into()]).unwrap();
        discard(d.path(), &["b.txt".into()]).unwrap();
        let s = scan(d.path());
        assert!(s.patch.is_empty() && s.untracked.is_empty());
    }

    #[test]
    fn putting_all_back_in_a_subfolder_keeps_the_changes_around_it() {
        let d = repo();
        let root = Path::new(d.path());
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/c.txt"), "c\n").unwrap();
        git(d.path(), &["add", "."]).unwrap();
        git(d.path(), &["commit", "-qm", "sub"]).unwrap();
        std::fs::write(root.join("a.txt"), "outside\n").unwrap();
        std::fs::write(root.join("sub/c.txt"), "changed\n").unwrap();
        std::fs::write(root.join("sub/new.txt"), "new\n").unwrap();
        std::fs::write(root.join("sub/staged.txt"), "staged\n").unwrap();
        git(d.path(), &["add", "sub/staged.txt"]).unwrap();

        let sub = root.join("sub");
        discard(sub.to_str().unwrap(), &[]).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("sub/c.txt")).unwrap(),
            "c\n"
        );
        assert!(!root.join("sub/new.txt").exists() && !root.join("sub/staged.txt").exists());
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "outside\n"
        );
    }

    #[test]
    fn a_rename_is_put_back_under_both_names() {
        let d = repo();
        git(d.path(), &["mv", "a.txt", "moved.txt"]).unwrap();
        discard(d.path(), &["moved.txt".into(), "a.txt".into()]).unwrap();
        let root = Path::new(d.path());
        assert!(root.join("a.txt").exists() && !root.join("moved.txt").exists());
        assert!(scan(d.path()).patch.is_empty());
    }

    #[test]
    fn a_commit_takes_the_folder_s_changes_and_new_files() {
        let d = repo();
        std::fs::write(Path::new(d.path()).join("a.txt"), "two\n").unwrap();
        std::fs::write(Path::new(d.path()).join("b.txt"), "new\n").unwrap();
        let id = commit(d.path(), "Change a, add b").unwrap();
        assert!(!id.is_empty());
        let s = scan(d.path());
        assert!(s.patch.is_empty() && s.untracked.is_empty());
        assert_eq!(
            git(d.path(), &["log", "-1", "--format=%s"]).unwrap().trim(),
            "Change a, add b"
        );
    }

    #[test]
    fn a_commit_in_a_subfolder_leaves_what_is_staged_around_it() {
        let d = repo();
        let root = Path::new(d.path());
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/c.txt"), "c\n").unwrap();
        std::fs::write(root.join("a.txt"), "staged outside\n").unwrap();
        git(d.path(), &["add", "a.txt"]).unwrap();
        commit(root.join("sub").to_str().unwrap(), "Add c").unwrap();
        let files = git(d.path(), &["show", "--name-only", "--format=", "HEAD"]).unwrap();
        assert_eq!(files.trim(), "sub/c.txt");
        let staged = git(d.path(), &["diff", "--cached", "--name-only"]).unwrap();
        assert_eq!(staged.trim(), "a.txt");
    }

    #[test]
    fn a_folder_outside_git_says_so() {
        let d = tempdir::Dir::new();
        assert!(!scan(d.path()).git);
    }
}
