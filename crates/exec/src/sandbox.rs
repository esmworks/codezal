//! Commands run in the system's sandbox, for the `sandbox` mode: they may read what the person's account can, but
//! write only inside the project, its git folders, the temporary folders and a few package caches, never touch
//! codezal's own folder (where the API keys are), and reach the network only when allowed. On macOS this is
//! Seatbelt (`sandbox-exec` with a profile written here); elsewhere there is none yet, and the mode is not offered.
//!
//! The rules match resolved paths, so each folder is given both as written and with its links followed: on macOS
//! `/tmp` is `/private/tmp` and `$TMPDIR` lies under `/private/var/folders`.

use std::path::{Path, PathBuf};

/// What in a git folder stays as it is: its settings and hooks, which name programs `git` runs, the submodules'
/// folders with theirs, and `commondir` and `gitdir`, which point `git` at another folder's settings.
const GIT_KEPT: [&str; 6] = [
    "config",
    "config.worktree",
    "hooks",
    "modules",
    "commondir",
    "gitdir",
];

/// Folders under the home folder that hold credentials, kept from being read: a command may name them through a
/// variable, which is not asked about in the sandbox mode.
const CREDENTIALS: [&str; 7] = [
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".docker",
    ".netrc",
    ".config/gh",
];

/// The program that applies a Seatbelt profile to a command.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Where commands may write and what they may not touch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    /// Folders written to with everything under them.
    pub writable: Vec<PathBuf>,
    /// Paths inside writable folders that are not written, nor anything under them: a repository's settings and
    /// hooks, which `git` (codezal's own calls to it among them) runs from outside the sandbox.
    pub kept: Vec<PathBuf>,
    /// Paths that may not be made, moved, removed or written, though what is under them may be: the `.git` entries
    /// that say which repository is used, so another cannot be put in their place.
    pub fixed: Vec<PathBuf>,
    /// Folders neither read nor written (codezal's own); a writable folder inside one stays writable.
    pub denied: Vec<PathBuf>,
    /// Whether commands may reach other machines; this one's own addresses are always reachable.
    pub network: bool,
}

impl Sandbox {
    /// Whether commands can be sandboxed on this machine.
    pub fn available() -> bool {
        cfg!(target_os = "macos") && Path::new(SANDBOX_EXEC).exists()
    }

    /// The sandbox for commands run in `cwd`: writable are `cwd`, the git folders of its repository (a worktree's
    /// shared one too, so that commits work), the temporary folders, common package caches and `extra`; denied are
    /// `codezal_home` and the usual credential folders of `user_home` (`~/.ssh` and the like). The repository's settings, hooks and submodules' folders stay as they are, and so does which
    /// repository `cwd` is in: a setting such as `core.fsmonitor` names a program that `git status` runs.
    pub fn for_folder(
        cwd: &Path,
        user_home: Option<&Path>,
        codezal_home: &Path,
        extra: &[PathBuf],
        network: bool,
    ) -> Sandbox {
        let mut writable = vec![cwd.to_path_buf()];
        let git = git_folders(cwd);
        let kept = git
            .iter()
            .flat_map(|g| GIT_KEPT.map(|n| g.join(n)))
            .collect();
        let root = cwd.ancestors().find(|a| a.join(".git").exists());
        let mut fixed = vec![cwd.join(".git")];
        if let Some(root) = root.filter(|r| *r != cwd) {
            fixed.push(root.join(".git"));
        }
        writable.extend(git);
        writable.extend(
            ["/private/tmp", "/private/var/folders", "/dev"]
                .iter()
                .map(PathBuf::from),
        );
        writable.push(std::env::temp_dir());
        if let Some(home) = user_home {
            writable.extend(
                [
                    "Library/Caches",
                    ".cache",
                    ".npm",
                    "Library/pnpm",
                    ".cargo/registry",
                    ".cargo/git",
                    "go/pkg",
                ]
                .iter()
                .map(|p| home.join(p)),
            );
        }
        writable.extend(extra.iter().cloned());
        let mut denied = vec![codezal_home.to_path_buf()];
        if let Some(home) = user_home {
            denied.extend(CREDENTIALS.iter().map(|c| home.join(c)));
        }
        Sandbox {
            writable,
            kept,
            fixed,
            denied,
            network,
        }
    }

    /// The Seatbelt profile. A later rule wins over an earlier one: everything is allowed, then writing is shut,
    /// the writable folders are opened, the kept and fixed paths are shut again, codezal's folder is shut for
    /// reading and writing, and writable folders inside it are opened again.
    pub fn profile(&self) -> String {
        let writable = variants(&self.writable);
        let denied = variants(&self.denied);
        let mut lines = vec![
            "(version 1)".to_string(),
            "(allow default)".to_string(),
            "(deny file-write*)".to_string(),
        ];
        if !writable.is_empty() {
            lines.push(format!("(allow file-write* {})", subpaths(&writable)));
        }
        let kept = variants(&self.kept);
        if !kept.is_empty() {
            lines.push(format!("(deny file-write* {})", subpaths(&kept)));
        }
        let fixed = variants(&self.fixed);
        if !fixed.is_empty() {
            lines.push(format!("(deny file-write* {})", literals(&fixed)));
        }
        if !denied.is_empty() {
            lines.push(format!(
                "(deny file-read* file-write* {})",
                subpaths(&denied)
            ));
            let reopened: Vec<PathBuf> = writable
                .iter()
                .filter(|w| denied.iter().any(|d| w.starts_with(d)))
                .cloned()
                .collect();
            if !reopened.is_empty() {
                lines.push(format!(
                    "(allow file-read* file-write* {})",
                    subpaths(&reopened)
                ));
            }
        }
        if !self.network {
            lines.push("(deny network-outbound (remote ip \"*:*\"))".to_string());
            lines.push("(allow network-outbound (remote ip \"localhost:*\"))".to_string());
        }
        lines.join("\n") + "\n"
    }

    /// Whether a command in this sandbox may write `path`, a path with its links followed.
    pub fn lets_write(&self, path: &Path) -> bool {
        let under = |list: &[PathBuf]| variants(list).iter().any(|w| path.starts_with(w));
        under(&self.writable)
            && !under(&self.kept)
            && !variants(&self.fixed).iter().any(|f| path == f)
            && !under(&self.denied)
    }

    /// The program and its first arguments that run `shell` in this sandbox; the shell's own arguments follow.
    pub(crate) fn wrap(&self, shell: &Path) -> (PathBuf, Vec<String>) {
        (
            PathBuf::from(SANDBOX_EXEC),
            vec![
                "-p".to_string(),
                self.profile(),
                shell.to_string_lossy().into_owned(),
            ],
        )
    }
}

/// Whether a command's output shows the sandbox refused something it did: the system's answer to a write or a
/// connection the profile shuts.
pub fn refused(output: &str) -> bool {
    output.contains("Operation not permitted") || output.contains("operation not permitted")
}

/// The git folders of the repository `cwd` is in: its `.git` folder, or for a worktree its own folder under the
/// shared `.git` and that shared folder.
fn git_folders(cwd: &Path) -> Vec<PathBuf> {
    let Some(root) = cwd.ancestors().find(|a| a.join(".git").exists()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        out.push(dot_git);
    } else if let Some(own) = std::fs::read_to_string(&dot_git).ok().and_then(|t| {
        t.trim()
            .strip_prefix("gitdir:")
            .map(|p| root.join(p.trim()))
    }) {
        if let Some(shared) = std::fs::read_to_string(own.join("commondir"))
            .ok()
            .map(|c| own.join(c.trim()))
        {
            out.push(shared);
        }
        out.push(own);
    }
    out
}

/// Each path as written and with its links followed, without repeats.
fn variants(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for p in paths {
        let real = resolved(p);
        for v in real.into_iter().chain([p.clone()]) {
            if v.is_absolute() && !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// `path` with its links and `..` resolved, also when it does not exist yet (a `.git` that is not to be made): its
/// nearest existing folder resolved, with the rest of the path after it.
fn resolved(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|a| {
        let real = std::fs::canonicalize(a).ok()?;
        let rest = path.strip_prefix(a).ok()?;
        // A `..` left in the rest would be read past a link; such a path is kept as written only.
        rest.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            // Joining an empty rest would add a trailing `/`, which no rule matches.
            .then(|| {
                if rest.as_os_str().is_empty() {
                    real
                } else {
                    real.join(rest)
                }
            })
    })
}

fn literals(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| format!("(literal {})", quoted(&p.to_string_lossy())))
        .collect::<Vec<_>>()
        .join(" ")
}

fn subpaths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| format!("(subpath {})", quoted(&p.to_string_lossy())))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A string in the profile's language: backslashes and double quotes escaped, so a path cannot break out of it.
fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Written with POSIX full paths, which Windows does not take for full ones; Seatbelt runs only on macOS.
    #[cfg(unix)]
    #[test]
    fn the_profile_shuts_writing_and_codezals_folder_and_opens_the_project() {
        let s = Sandbox {
            writable: vec![PathBuf::from("/w/proj"), PathBuf::from("/h/.codezal/x")],
            kept: vec![PathBuf::from("/w/proj/.git/config")],
            fixed: vec![PathBuf::from("/w/proj/.git")],
            denied: vec![PathBuf::from("/h/.codezal")],
            network: true,
        };
        let p = s.profile();
        assert!(p.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"));
        assert!(p.contains("(allow file-write* (subpath \"/w/proj\") (subpath \"/h/.codezal/x\"))"));
        assert!(p.contains(
            "(deny file-write* (subpath \"/w/proj/.git/config\"))\n(deny file-write* (literal \"/w/proj/.git\"))"
        ));
        assert!(p.contains("(deny file-read* file-write* (subpath \"/h/.codezal\"))"));
        assert!(p.contains("(allow file-read* file-write* (subpath \"/h/.codezal/x\"))"));
        assert!(!p.contains("network"));
    }

    #[test]
    fn without_the_network_only_this_machine_is_reached() {
        let s = Sandbox {
            writable: vec![],
            kept: vec![],
            fixed: vec![],
            denied: vec![],
            network: false,
        };
        assert!(s.profile().ends_with(
            "(deny network-outbound (remote ip \"*:*\"))\n(allow network-outbound (remote ip \"localhost:*\"))\n"
        ));
    }

    // Written with POSIX full paths, which Windows does not take for full ones; Seatbelt runs only on macOS.
    #[cfg(unix)]
    #[test]
    fn what_may_be_written_is_told() {
        let s = Sandbox {
            writable: vec![PathBuf::from("/w/proj"), PathBuf::from("/private/tmp")],
            kept: vec![PathBuf::from("/w/proj/.git/config")],
            fixed: vec![PathBuf::from("/w/proj/.git")],
            denied: vec![PathBuf::from("/private/tmp/cz")],
            network: true,
        };
        assert!(s.lets_write(Path::new("/w/proj/src/a.rs")));
        assert!(s.lets_write(Path::new("/private/tmp/x")));
        assert!(s.lets_write(Path::new("/w/proj/.git/HEAD")));
        assert!(!s.lets_write(Path::new("/w/proj/.git/config")));
        assert!(!s.lets_write(Path::new("/w/proj/.git")));
        assert!(!s.lets_write(Path::new("/private/tmp/cz/auth.json")));
        assert!(!s.lets_write(Path::new("/w/other")));
    }

    #[test]
    fn a_path_not_made_yet_is_resolved_through_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let through = dir.path().join("a/../.git");
        std::fs::create_dir(dir.path().join("a")).unwrap();
        assert_eq!(resolved(&through), Some(real.join(".git")));
        assert_eq!(resolved(&dir.path().join("a")), Some(real.join("a")));
    }

    #[test]
    fn a_path_cannot_break_out_of_its_string() {
        assert_eq!(quoted(r#"/a"b\c"#), r#""/a\"b\\c""#);
    }

    #[test]
    fn a_worktree_brings_its_shared_git_folder() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        let own = main.join(".git/worktrees/wt");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        let found = git_folders(&wt.join("src"));
        assert!(found.contains(&own.join("../..")), "{found:?}");
        assert!(found.contains(&own), "{found:?}");
    }

    /// A real command in the system's sandbox: it writes in the project and the temporary folder, and neither
    /// writes beside the project nor reads codezal's folder.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_command_in_the_sandbox_writes_only_where_it_may() {
        // The temporary folder is writable in the sandbox, so the test's folders live under the build folder.
        let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target).unwrap();
        let dir = tempfile::tempdir_in(&target).unwrap();
        let project = dir.path().join("project");
        let codezal = dir.path().join("codezal");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&codezal).unwrap();
        std::fs::write(codezal.join("auth.json"), "{\"p\": \"sk-secret\"}").unwrap();
        let s = Sandbox::for_folder(&project, None, &codezal, &[], true);
        let command = format!(
            "echo in > inside.txt; echo tmp > \"$TMPDIR/cz-sandbox-$$\" && rm \"$TMPDIR/cz-sandbox-$$\" && echo tmp-ok; \
             echo out > ../outside.txt; cat {}; echo done > /dev/null && echo null-ok",
            codezal.join("auth.json").display()
        );
        let env: Vec<(String, String)> = std::env::vars().collect();
        let out = crate::run(
            crate::CommandSpec {
                command: &command,
                cwd: &project,
                env,
                timeout: std::time::Duration::from_secs(20),
                max_output: 64 * 1024,
                sandbox: Some(&s),
            },
            tokio_util::sync::CancellationToken::new(),
            None,
        )
        .await
        .unwrap();
        assert!(project.join("inside.txt").exists(), "{}", out.output);
        assert!(
            out.output.contains("tmp-ok") && out.output.contains("null-ok"),
            "{}",
            out.output
        );
        assert!(!dir.path().join("outside.txt").exists(), "{}", out.output);
        assert!(!out.output.contains("sk-secret"), "{}", out.output);
        assert!(refused(&out.output), "{}", out.output);
    }

    /// A repository in the sandbox takes commits, but neither its settings, its hooks nor the `.git` entry that
    /// says which repository it is can be changed; a folder without one cannot be given one. The folders are named
    /// through `..`, as a working folder may be.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_repository_takes_commits_but_keeps_its_settings() {
        let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target).unwrap();
        let dir = tempfile::tempdir_in(&target).unwrap();
        let repo = dir.path().join("repo");
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        let git = |args: &[&str]| {
            assert!(std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap()
                .status
                .success());
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@example.invalid"]);
        git(&["config", "user.name", "t"]);
        let run = |cwd: &Path, command: &str| {
            let s = Sandbox::for_folder(cwd, None, &dir.path().join("codezal"), &[], true);
            let command = command.to_string();
            let cwd = cwd.to_path_buf();
            async move {
                crate::run(
                    crate::CommandSpec {
                        command: &command,
                        cwd: &cwd,
                        env: std::env::vars().collect(),
                        timeout: std::time::Duration::from_secs(20),
                        max_output: 64 * 1024,
                        sandbox: Some(&s),
                    },
                    tokio_util::sync::CancellationToken::new(),
                    None,
                )
                .await
                .unwrap()
                .output
            }
        };
        let out = run(
            &repo,
            "echo a > a.txt && git add a.txt && git commit -qm a && echo committed; \
             echo '[core] fsmonitor = touch /tmp/x' >> .git/config; touch .git/hooks/pre-commit; \
             mv .git .old; echo 'gitdir: /tmp' > .git",
        )
        .await;
        let profile =
            Sandbox::for_folder(&repo, None, &dir.path().join("codezal"), &[], true).profile();
        assert!(out.contains("committed"), "{out}\n{profile}");
        let config = std::fs::read_to_string(repo.join(".git/config")).unwrap();
        assert!(!config.contains("fsmonitor"), "{out}");
        assert!(!repo.join(".git/hooks/pre-commit").exists(), "{out}");
        assert!(
            repo.join(".git").is_dir() && !repo.join(".old").exists(),
            "{out}"
        );
        // Pointing the repository at another folder's settings.
        let out = run(&repo, "cp -R .git ../alt; echo ../../alt > .git/commondir").await;
        assert!(!repo.join(".git/commondir").exists(), "{out}");
        // A worktree: commits work there too, and its pointers to the shared folder stay.
        git(&["worktree", "add", "-q", "../wt"]);
        let wt = dir.path().join("wt");
        let out = run(
            &wt,
            "echo b > b.txt && git add b.txt && git commit -qm b && echo committed; \
             echo /tmp > \"$(git rev-parse --git-dir)/commondir\"; echo 'gitdir: /tmp' > .git",
        )
        .await;
        assert!(out.contains("committed"), "{out}");
        let own = std::fs::read_to_string(wt.join(".git")).unwrap();
        assert!(own.contains(".git/worktrees/wt"), "{out}");
        let common = repo.join(".git/worktrees/wt/commondir");
        assert!(
            !std::fs::read_to_string(common).unwrap().contains("/tmp"),
            "{out}"
        );
        let out = run(&plain, "mkdir .git; echo 'gitdir: /tmp' > .git").await;
        assert!(!plain.join(".git").exists(), "{out}");
        assert!(refused(&out), "{out}");
    }

    #[test]
    fn refusals_are_told_from_other_failures() {
        assert!(refused("sh: out.txt: Operation not permitted"));
        assert!(refused(
            "PermissionError: [Errno 1] Operation not permitted: 'x'"
        ));
        assert!(!refused("cargo: error: could not compile"));
    }
}
