//! Snapshots of the working folder's files, taken before each user message, so that going back to that message
//! can put the files back as they were.
//!
//! The snapshots live in a git repository of their own under `<home>/snapshots/`, one per repository worked in,
//! with the repository's folder as its work tree: the user's `.git` is never read from or written to, and the
//! store needs nothing of it. A snapshot is a tree written from the folder as it is (`add -A`, `write-tree`), so
//! it holds what commands changed as well as what the file tools did; no commit or branch is made. What
//! `.gitignore` leaves out (`node_modules`, build output) is left out here too, and is never put back.
//!
//! Putting a snapshot back changes only the files that differ from it: it takes a snapshot of the folder as it is
//! now first (so that the step can be undone), writes back the files that were changed or deleted since, and
//! deletes the files made since. Snapshots are taken only inside a git repository that is neither the home folder
//! nor the root, and only when `git` can be run.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// How long a snapshot may take before the message goes on without one.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(20);

/// One git command runs at a time in this process: they share the store's index.
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Settings for every command: line endings and file names as they are, no file system monitor, no advice
/// about repositories inside the folder, and no automatic garbage collection.
const CONFIG: &[&str] = &[
    "core.autocrlf=false",
    "core.safecrlf=false",
    "core.fsmonitor=false",
    "core.quotepath=false",
    "core.longpaths=true",
    "advice.addEmbeddedRepo=false",
    "gc.auto=0",
];

/// Variables that would point git at another repository, index or object store than the store's.
const GIT_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CEILING_DIRECTORIES",
];

#[derive(Debug, Clone)]
pub struct Snapshots {
    git_dir: PathBuf,
    work_tree: PathBuf,
}

/// What putting a snapshot back did.
#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    /// The snapshot of the folder taken just before, which puts it back as it was.
    pub before: String,
    /// The files written back or deleted, relative to the repository's folder.
    pub paths: Vec<String>,
}

impl Snapshots {
    /// The store for the repository `cwd` is in, or `None` outside a repository, or when the repository is the
    /// home folder or the root (a snapshot would take in everything).
    pub fn for_folder(codezal_home: &Path, cwd: &Path) -> Option<Snapshots> {
        let root = crate::folders::real(&crate::prompt::git_root(&crate::folders::real(cwd))?);
        let home = codezal_store::home_dir().map(|h| crate::folders::real(&h));
        if root.parent().is_none() || home.as_deref() == Some(root.as_path()) {
            return None;
        }
        Some(Snapshots::at(
            codezal_home.join("snapshots").join(format!(
                "{:016x}",
                fnv1a(root.as_os_str().as_encoded_bytes())
            )),
            root,
        ))
    }

    fn at(git_dir: PathBuf, work_tree: PathBuf) -> Snapshots {
        Snapshots { git_dir, work_tree }
    }

    pub fn work_tree(&self) -> &Path {
        &self.work_tree
    }

    /// Takes a snapshot of the folder and returns its id.
    pub async fn capture(&self) -> Result<String, String> {
        let _one = LOCK.lock().await;
        self.capture_locked().await
    }

    async fn capture_locked(&self) -> Result<String, String> {
        self.ensure().await?;
        self.git(&["add", "-A"], None).await?;
        let tree = self.git(&["write-tree"], None).await?;
        let tree = String::from_utf8_lossy(&tree).trim().to_string();
        if tree.is_empty() {
            return Err("git write-tree gave no tree".into());
        }
        Ok(tree)
    }

    /// Puts the folder back as it was in snapshot `tree`.
    pub async fn restore(&self, tree: &str) -> Result<Restored, String> {
        let _one = LOCK.lock().await;
        let before = self.capture_locked().await?;
        let diff = self
            .git(
                &[
                    "diff-tree",
                    "-r",
                    "-z",
                    "--no-renames",
                    "--raw",
                    tree,
                    &before,
                ],
                None,
            )
            .await?;
        let (write_back, delete) = changes(&diff);
        if !write_back.is_empty() {
            let mut list = Vec::new();
            for p in &write_back {
                list.extend_from_slice(p.as_bytes());
                list.push(0);
            }
            self.git(
                &[
                    "checkout",
                    tree,
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ],
                Some(list),
            )
            .await?;
        }
        for p in &delete {
            let path = self.work_tree.join(p);
            match std::fs::remove_file(&path) {
                Ok(()) => remove_empty_parents(&path, &self.work_tree),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot delete {}: {e}", path.display())),
            }
        }
        let mut paths: Vec<String> = write_back.into_iter().chain(delete).collect();
        paths.sort();
        Ok(Restored { before, paths })
    }

    /// Makes the store on first use.
    async fn ensure(&self) -> Result<(), String> {
        if self.git_dir.join("HEAD").exists() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.git_dir)
            .map_err(|e| format!("cannot make {}: {e}", self.git_dir.display()))?;
        self.git(&["init", "-q"], None).await.map(|_| ())
    }

    /// Runs git on the store with the folder as its work tree; the output, or the error git gave.
    async fn git(&self, args: &[&str], stdin: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
        let mut cmd = Command::new("git");
        cmd.arg("--git-dir")
            .arg(&self.git_dir)
            .arg("--work-tree")
            .arg(&self.work_tree);
        for c in CONFIG {
            cmd.args(["-c", c]);
        }
        // An agent started without a console (by an editor) would otherwise flash a window for every snapshot.
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        cmd.args(args)
            .current_dir(&self.work_tree)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for v in GIT_ENV {
            cmd.env_remove(v);
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot run git: {e}"))?;
        if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
            pipe.write_all(&input)
                .await
                .map_err(|e| format!("cannot write to git: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .await
            .map_err(|e| format!("git failed: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("git {} failed: {}", args[0], err.trim()));
        }
        Ok(out.stdout)
    }
}

/// From `diff-tree --raw -z` between a snapshot and now: the files to write back from the snapshot (changed or
/// deleted since) and the files to delete (made since). Repositories inside the folder are left alone.
fn changes(raw: &[u8]) -> (Vec<String>, Vec<String>) {
    let mut write_back = Vec::new();
    let mut delete = Vec::new();
    let mut fields = raw.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        let meta = String::from_utf8_lossy(meta);
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, _, _, status] = parts[..] else {
            continue;
        };
        if old_mode == "160000" || new_mode == "160000" {
            continue;
        }
        let path = String::from_utf8_lossy(path).into_owned();
        if status.starts_with('A') {
            delete.push(path);
        } else {
            write_back.push(path);
        }
    }
    (write_back, delete)
}

/// Removes the folders a deleted file leaves empty, up to the work tree.
fn remove_empty_parents(file: &Path, work_tree: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == work_tree || !d.starts_with(work_tree) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// A hash that stays the same across builds, for the store's folder name.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_present() -> bool {
        std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[tokio::test]
    async fn puts_the_folder_back_and_can_undo_that() {
        if !git_present() {
            eprintln!("git not found; skipping");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let repo = crate::folders::real(&tmp.path().join("repo"));
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&repo.join(".gitignore"), "build/\n");
        write(&repo.join("a.txt"), "a1");
        write(&repo.join("sub/b.txt"), "b1");
        write(&repo.join("build/out"), "o1");
        let s = Snapshots::at(tmp.path().join("store"), repo.clone());

        let first = s.capture().await.unwrap();
        write(&repo.join("a.txt"), "a2");
        std::fs::remove_file(repo.join("sub/b.txt")).unwrap();
        write(&repo.join("new/deep/c.txt"), "c");
        write(&repo.join("build/out"), "o2");

        let back = s.restore(&first).await.unwrap();
        assert_eq!(back.paths, ["a.txt", "new/deep/c.txt", "sub/b.txt"]);
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "a1");
        assert_eq!(
            std::fs::read_to_string(repo.join("sub/b.txt")).unwrap(),
            "b1"
        );
        assert!(
            !repo.join("new").exists(),
            "the folders the new file was in are gone"
        );
        // Ignored files are not in snapshots and stay as they are.
        assert_eq!(
            std::fs::read_to_string(repo.join("build/out")).unwrap(),
            "o2"
        );
        // The user's own `.git` is left alone.
        assert_eq!(std::fs::read_dir(repo.join(".git")).unwrap().count(), 0);

        // The snapshot taken before puts it all back again.
        s.restore(&back.before).await.unwrap();
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "a2");
        assert!(!repo.join("sub/b.txt").exists());
        assert_eq!(
            std::fs::read_to_string(repo.join("new/deep/c.txt")).unwrap(),
            "c"
        );
    }

    #[tokio::test]
    async fn names_with_wildcards_and_spaces_are_taken_as_they_are() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let repo = crate::folders::real(&tmp.path().join("repo"));
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&repo.join("*"), "star");
        write(&repo.join("a b.txt"), "1");
        write(&repo.join("other.txt"), "keep");
        let s = Snapshots::at(tmp.path().join("store"), repo.clone());
        let first = s.capture().await.unwrap();
        write(&repo.join("*"), "changed");
        write(&repo.join("a b.txt"), "2");
        s.restore(&first).await.unwrap();
        assert_eq!(std::fs::read_to_string(repo.join("*")).unwrap(), "star");
        assert_eq!(std::fs::read_to_string(repo.join("a b.txt")).unwrap(), "1");
        assert_eq!(
            std::fs::read_to_string(repo.join("other.txt")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn only_a_repository_below_home_gets_a_store() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("app")).unwrap();
        std::fs::create_dir_all(tmp.path().join("plain")).unwrap();
        let home = tmp.path().join("codezal");
        let s = Snapshots::for_folder(&home, &repo.join("app")).unwrap();
        assert_eq!(s.work_tree(), crate::folders::real(&repo));
        assert!(s.git_dir.starts_with(home.join("snapshots")));
        assert!(Snapshots::for_folder(&home, &tmp.path().join("plain")).is_none());
        assert_eq!(fnv1a(b"abc"), 0xe71f_a219_0541_574b);
    }
}
