//! Snapshots of the working folder's files, taken before each user message and when its turn ends, so that going
//! back to that message can put back the files its turns changed.
//!
//! The snapshots live in a git repository of their own under `<home>/snapshots/`, one per repository worked in,
//! with the repository's folder as its work tree: the user's `.git` is never written to, and only its
//! `info/exclude` is read. A snapshot is a tree written from the folder as it is (`add -A`, `write-tree`), so it
//! holds what commands changed as well as what the file tools did; no commit or branch is made. What the
//! repository ignores (`node_modules`, build output) is left out here too, and is never put back.
//!
//! Going back puts back only the files that changed during the session's turns since that message (between each
//! turn's two snapshots), so what the user or another session changed in between stays. It takes a snapshot of
//! the folder as it is now first, so that the step can be undone, and if putting the files back fails half way it
//! puts the files it had already changed back as they were.
//!
//! The trees a session may still go back to are kept under refs named after the day they were made; those older
//! than [`KEEP_DAYS`] are dropped, with what only they held, once a day. Snapshots are taken only inside a git
//! repository that is neither the home folder nor the root, and only when `git` can be run.
//!
//! Codezal's sessions keep them to go back; the desktop window keeps them around each turn of a chat on another
//! agent too, to list the files the turn changed by commands as well as by its file tools. Both use one store per
//! repository, so neither writes to it while the other does.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

mod paths;

pub use paths::real;

/// How long a snapshot may take before the message goes on without one.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(20);

/// How many days the files of a message can be gone back to.
pub const KEEP_DAYS: i64 = 30;

/// One git command runs at a time in this process; the lock file does the same across processes.
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Settings for every command: line endings and file names as they are, no file system monitor, no advice
/// about repositories inside the folder, and no automatic garbage collection (pruning is done here, under the
/// lock).
const CONFIG: &[&str] = &[
    "core.autocrlf=false",
    "core.safecrlf=false",
    "core.fsmonitor=false",
    "core.quotepath=false",
    "core.longpaths=true",
    "advice.addEmbeddedRepo=false",
    "gc.auto=0",
];

/// Variables that would point git at another repository, index or object store than the one meant.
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

const REFS: &str = "refs/codezal/";

#[derive(Debug, Clone)]
pub struct Snapshots {
    git_dir: PathBuf,
    work_tree: PathBuf,
}

/// Which files going back may change.
#[derive(Debug, Clone)]
pub enum Scope {
    /// The files changed between each pair of snapshots: a turn's start and its end, or now when the end is
    /// not known.
    Turns(Vec<(String, Option<String>)>),
    /// These files.
    Paths(Vec<String>),
}

/// Why no snapshot was taken.
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureError {
    /// The store stayed locked by another command (another session's snapshot, or pruning) for
    /// [`CAPTURE_TIMEOUT`]: worth trying again for the next message.
    Busy,
    /// Git failed or took longer than [`CAPTURE_TIMEOUT`].
    Failed(String),
}

/// What putting a snapshot back did.
#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    /// The snapshot of the folder taken just before, which puts it back as it was.
    pub before: String,
    /// The files written back or deleted, relative to the repository's folder.
    pub paths: Vec<String>,
}

/// One file that differs between two snapshots, with git's status letter: `A` only in the second, `D` only in
/// the first, anything else in both.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub status: char,
    /// Relative to the work tree.
    pub path: String,
}

/// Held while git runs on the store: no other command of this process or another one runs meanwhile.
struct Held {
    _one: tokio::sync::MutexGuard<'static, ()>,
    _file: std::fs::File,
}

impl Snapshots {
    /// The store for the repository `cwd` is in, or `None` outside a repository, or when the repository is the
    /// person's `home` folder or the root (a snapshot would take in everything).
    pub fn for_folder(codezal_home: &Path, cwd: &Path, home: Option<&Path>) -> Option<Snapshots> {
        let root = real(&paths::git_root(&real(cwd))?);
        let home = home.map(real);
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

    /// Takes a snapshot of the folder for `session` and keeps it as `name` under the message whose snapshot is
    /// `start` (the new one itself when `None`). Returns its id. Waiting for the store and the snapshot itself
    /// each get [`CAPTURE_TIMEOUT`]; a git stopped for taking too long is killed.
    pub async fn capture(
        &self,
        session: &str,
        start: Option<&str>,
        name: &str,
    ) -> Result<String, CaptureError> {
        let _held = tokio::time::timeout(CAPTURE_TIMEOUT, self.lock())
            .await
            .map_err(|_| CaptureError::Busy)?
            .map_err(CaptureError::Failed)?;
        let work = async {
            let tree = self.capture_locked().await?;
            self.keep_locked(session, start.unwrap_or(&tree), name, &tree)
                .await?;
            Ok(tree)
        };
        tokio::time::timeout(CAPTURE_TIMEOUT, work)
            .await
            .map_err(|_| CaptureError::Failed("it took too long".into()))?
            .map_err(CaptureError::Failed)
    }

    /// The snapshots taken when `session`'s turns ended, by the snapshot taken when each began.
    pub async fn turn_ends(&self, session: &str) -> Result<HashMap<String, String>, String> {
        let _held = self.lock().await?;
        self.ensure().await?;
        let pattern = format!("{REFS}*/{session}/*/end");
        let out = self
            .git(
                &[
                    "for-each-ref",
                    "--format=%(refname) %(objectname)",
                    &pattern,
                ],
                None,
            )
            .await?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| {
                let (name, tree) = line.split_once(' ')?;
                let start = name.strip_suffix("/end")?.rsplit('/').next()?;
                Some((start.to_string(), tree.to_string()))
            })
            .collect())
    }

    /// The files each of `starts`' turns changed, whatever changed them, by the snapshot the turn began with:
    /// what differs between that snapshot and the one taken when the turn ended. A turn whose end was not kept
    /// is left out. Paths are relative to the work tree.
    pub async fn turn_changes(
        &self,
        session: &str,
        starts: &[&str],
    ) -> Result<HashMap<String, Vec<String>>, String> {
        let ends = self.turn_ends(session).await?;
        let _held = self.lock().await?;
        let mut out = HashMap::new();
        for start in starts {
            let Some(end) = ends.get(*start) else {
                continue;
            };
            if out.contains_key(*start) {
                continue;
            }
            let paths = self
                .diff(start, end)
                .await?
                .into_iter()
                .map(|c| c.path)
                .collect();
            out.insert(start.to_string(), paths);
        }
        Ok(out)
    }

    /// The files that differ between snapshots `from` and `to`, whatever changed them.
    pub async fn changed(&self, from: &str, to: &str) -> Result<Vec<Change>, String> {
        let _held = self.lock().await?;
        self.diff(from, to).await
    }

    /// The bytes of file `path` (relative to the work tree) in snapshot `tree`, unless it is larger than `limit`:
    /// `Ok(None)` when the snapshot has no such file or it is too large to read.
    pub async fn file(
        &self,
        tree: &str,
        path: &str,
        limit: u64,
    ) -> Result<Option<Vec<u8>>, String> {
        let object = format!("{tree}:{path}");
        let Ok(size) = self.git(&["cat-file", "-s", &object], None).await else {
            return Ok(None);
        };
        let size: u64 = String::from_utf8_lossy(&size)
            .trim()
            .parse()
            .unwrap_or(u64::MAX);
        if size > limit {
            return Ok(None);
        }
        self.git(&["cat-file", "blob", &object], None)
            .await
            .map(Some)
    }

    /// Puts back, as they were in snapshot `tree`, the files `scope` names that differ from now. The snapshot
    /// taken just before is kept for `session`, for the step to be undone.
    pub async fn restore(
        &self,
        session: &str,
        tree: &str,
        scope: &Scope,
    ) -> Result<Restored, String> {
        let _held = self.lock().await?;
        self.ensure().await?;
        if self
            .git(&["cat-file", "-e", &format!("{tree}^{{tree}}")], None)
            .await
            .is_err()
        {
            return Err(format!(
                "the files of that message are no longer kept (they are kept {KEEP_DAYS} days)"
            ));
        }
        let before = self.capture_locked().await?;
        self.keep_locked(session, &before, "undo", &before).await?;
        let only: HashSet<String> = match scope {
            Scope::Paths(paths) => paths.iter().cloned().collect(),
            Scope::Turns(spans) => {
                let mut only = HashSet::new();
                for (from, to) in spans {
                    let to = to.as_deref().unwrap_or(&before);
                    only.extend(self.diff(from, to).await?.into_iter().map(|c| c.path));
                }
                only
            }
        };
        let changes: Vec<Change> = self
            .diff(tree, &before)
            .await?
            .into_iter()
            .filter(|c| only.contains(&c.path))
            .collect();
        let pick = |f: fn(char) -> bool| -> Vec<&str> {
            changes
                .iter()
                .filter(|c| f(c.status))
                .map(|c| c.path.as_str())
                .collect()
        };
        // Made since: deleted. Changed or deleted since: written back from the snapshot.
        if let Err(e) = self
            .apply(tree, &pick(|s| s != 'A'), &pick(|s| s == 'A'))
            .await
        {
            // Half done: what was changed goes back to how it was, so the folder is not left in between.
            let undone = self
                .apply(&before, &pick(|s| s != 'D'), &pick(|s| s == 'D'))
                .await;
            return Err(match undone {
                Ok(()) => format!("{e}; the files were left as they were"),
                Err(u) => format!("{e}; putting the files back as they were failed too: {u}"),
            });
        }
        let mut paths: Vec<String> = changes.into_iter().map(|c| c.path).collect();
        paths.sort();
        Ok(Restored { before, paths })
    }

    /// Drops the snapshots older than [`KEEP_DAYS`] and what only they held, at most once a day.
    pub async fn prune_if_due(&self) -> Result<(), String> {
        let stamp = self.git_dir.join("codezal-pruned");
        let due = std::fs::metadata(&stamp)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|age| age > Duration::from_secs(24 * 60 * 60));
        if !due {
            return Ok(());
        }
        let _held = self.lock().await?;
        self.ensure().await?;
        let cutoff = day(chrono::Utc::now() - chrono::Duration::days(KEEP_DAYS));
        let out = self
            .git(&["for-each-ref", "--format=%(refname)", REFS], None)
            .await?;
        let mut drop = String::new();
        for name in String::from_utf8_lossy(&out).lines() {
            let made = name.strip_prefix(REFS).and_then(|r| r.split('/').next());
            if made.is_some_and(|d| d < cutoff.as_str()) {
                drop.push_str(&format!("delete {name}\n"));
            }
        }
        if !drop.is_empty() {
            self.git(&["update-ref", "--stdin"], Some(drop.into_bytes()))
                .await?;
        }
        self.git(&["prune", "--expire=now"], None).await?;
        std::fs::write(&stamp, b"").map_err(|e| format!("cannot write {}: {e}", stamp.display()))
    }

    /// Takes the store's locks. An `index.lock` found then was left by a git that was killed (a snapshot that
    /// took too long), since every git command on the store runs under these locks; it is removed, or every
    /// later command would fail on it.
    async fn lock(&self) -> Result<Held, String> {
        let one = LOCK.lock().await;
        std::fs::create_dir_all(&self.git_dir)
            .map_err(|e| format!("cannot make {}: {e}", self.git_dir.display()))?;
        let path = self.git_dir.join("codezal.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(std::fs::TryLockError::Error(e)) => {
                    return Err(format!("cannot lock {}: {e}", path.display()));
                }
            }
        }
        let _ = std::fs::remove_file(self.git_dir.join("index.lock"));
        Ok(Held {
            _one: one,
            _file: file,
        })
    }

    async fn capture_locked(&self) -> Result<String, String> {
        self.ensure().await?;
        self.copy_excludes().await;
        self.git(&["add", "-A"], None).await?;
        let tree = self.git(&["write-tree"], None).await?;
        let tree = String::from_utf8_lossy(&tree).trim().to_string();
        if tree.is_empty() {
            return Err("git write-tree gave no tree".into());
        }
        Ok(tree)
    }

    /// Keeps `tree` from being pruned, as `name` under `start` for `session`.
    async fn keep_locked(
        &self,
        session: &str,
        start: &str,
        name: &str,
        tree: &str,
    ) -> Result<(), String> {
        let safe = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        };
        if !safe(session) || !safe(start) {
            return Err(format!("cannot keep a snapshot for session {session:?}"));
        }
        let name = format!("{REFS}{}/{session}/{start}/{name}", day(chrono::Utc::now()));
        self.git(&["update-ref", &name, tree], None)
            .await
            .map(|_| ())
    }

    /// Makes the store on first use.
    async fn ensure(&self) -> Result<(), String> {
        if self.git_dir.join("HEAD").exists() {
            return Ok(());
        }
        self.git(&["init", "-q"], None).await.map(|_| ())
    }

    /// Gives the store the repository's own `info/exclude`, which git reads only from the repository it works
    /// on: files left out only there are left out of snapshots too, and never deleted or put back.
    async fn copy_excludes(&self) {
        let mut cmd = git_command();
        cmd.arg("-C")
            .arg(&self.work_tree)
            .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        let text = match cmd.output().await {
            Ok(out) if out.status.success() => {
                let common = String::from_utf8_lossy(&out.stdout).trim().to_string();
                std::fs::read(Path::new(&common).join("info").join("exclude")).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let ours = self.git_dir.join("info").join("exclude");
        if std::fs::read(&ours).ok().as_deref() != Some(text.as_slice()) {
            if let Err(e) = std::fs::create_dir_all(self.git_dir.join("info"))
                .and_then(|()| std::fs::write(&ours, &text))
            {
                tracing::warn!("cannot write {}: {e}", ours.display());
            }
        }
    }

    /// The files that differ between two snapshots. Repositories inside the folder are left alone.
    async fn diff(&self, from: &str, to: &str) -> Result<Vec<Change>, String> {
        let raw = self
            .git(
                &["diff-tree", "-r", "-z", "--no-renames", "--raw", from, to],
                None,
            )
            .await?;
        Ok(changes(&raw))
    }

    /// Writes `write` back from snapshot `tree` and deletes `delete`, deleting first so that a file can take
    /// the place of a folder and the other way round.
    async fn apply(&self, tree: &str, write: &[&str], delete: &[&str]) -> Result<(), String> {
        for p in delete {
            let path = self.work_tree.join(p);
            match std::fs::remove_file(&path) {
                Ok(()) => remove_empty_parents(&path, &self.work_tree),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot delete {}: {e}", path.display())),
            }
        }
        if write.is_empty() {
            return Ok(());
        }
        let mut list = Vec::new();
        for p in write {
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
        .await
        .map(|_| ())
    }

    /// Runs git on the store with the folder as its work tree; the output, or the error git gave.
    async fn git(&self, args: &[&str], stdin: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
        let mut cmd = git_command();
        cmd.arg("--git-dir")
            .arg(&self.git_dir)
            .arg("--work-tree")
            .arg(&self.work_tree);
        for c in CONFIG {
            cmd.args(["-c", c]);
        }
        cmd.args(args)
            .current_dir(&self.work_tree)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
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
            return Err(format!(
                "git {} failed: {}",
                args.first().copied().unwrap_or(""),
                err.trim()
            ));
        }
        Ok(out.stdout)
    }
}

/// `git`, told nothing by the environment about which repository to use, never prompting, and killed when
/// dropped (a snapshot that took too long).
pub fn git_command() -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .kill_on_drop(true);
    for v in GIT_ENV {
        cmd.env_remove(v);
    }
    // An agent started without a console (by an editor) would otherwise flash a window for every snapshot.
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// The day a ref is named after, which orders as text.
fn day(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y%m%d").to_string()
}

/// From `diff-tree --raw -z`: each file with its status. Repositories inside the folder are left out.
fn changes(raw: &[u8]) -> Vec<Change> {
    let mut out = Vec::new();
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
        out.push(Change {
            status: status.chars().next().unwrap_or('M'),
            path: String::from_utf8_lossy(path).into_owned(),
        });
    }
    out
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

    /// Set to skip the tests that need git where it is not installed.
    const SKIP: &str = "CODEZAL_SKIP_GIT_TESTS";

    /// Whether git can run the test. Without it the test fails, since a skipped test passes in silence and would
    /// look as if it ran; with CODEZAL_SKIP_GIT_TESTS set it is skipped instead.
    fn git_present() -> bool {
        let found = std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        if found {
            return true;
        }
        if std::env::var_os(SKIP).is_some() {
            eprintln!("git not found and {SKIP} is set; skipping");
            return false;
        }
        panic!("git not found: snapshots are kept in a git store. Install it, or set {SKIP}=1 to skip.");
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    /// A repository made with `git init`, and a store for it.
    fn repo(tmp: &Path) -> (PathBuf, Snapshots) {
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .status()
            .unwrap()
            .success());
        let repo = real(&repo);
        let s = Snapshots::at(tmp.join("store"), repo.clone());
        (repo, s)
    }

    fn since(start: &str) -> Scope {
        Scope::Turns(vec![(start.to_string(), None)])
    }

    #[tokio::test]
    async fn puts_the_folder_back_and_can_undo_that() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join(".gitignore"), "build/\n");
        write(&repo.join("a.txt"), "a1");
        write(&repo.join("sub/b.txt"), "b1");
        write(&repo.join("build/out"), "o1");

        let first = s.capture("s1", None, "start").await.unwrap();
        write(&repo.join("a.txt"), "a2");
        std::fs::remove_file(repo.join("sub/b.txt")).unwrap();
        write(&repo.join("new/deep/c.txt"), "c");
        write(&repo.join("build/out"), "o2");

        let back = s.restore("s1", &first, &since(&first)).await.unwrap();
        assert_eq!(back.paths, ["a.txt", "new/deep/c.txt", "sub/b.txt"]);
        assert_eq!(read(&repo.join("a.txt")).unwrap(), "a1");
        assert_eq!(read(&repo.join("sub/b.txt")).unwrap(), "b1");
        assert!(
            !repo.join("new").exists(),
            "the folders the new file was in are gone"
        );
        // Ignored files are not in snapshots and stay as they are.
        assert_eq!(read(&repo.join("build/out")).unwrap(), "o2");

        // The snapshot taken before puts it all back again.
        s.restore("s1", &back.before, &Scope::Paths(back.paths.clone()))
            .await
            .unwrap();
        assert_eq!(read(&repo.join("a.txt")).unwrap(), "a2");
        assert!(!repo.join("sub/b.txt").exists());
        assert_eq!(read(&repo.join("new/deep/c.txt")).unwrap(), "c");
        // The user's repository has nothing staged.
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["diff", "--cached", "--name-only"])
            .output()
            .unwrap();
        assert!(status.stdout.is_empty());
    }

    #[tokio::test]
    async fn only_what_the_turns_changed_goes_back() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join("agent.txt"), "1");
        write(&repo.join("user.txt"), "1");
        let start = s.capture("s1", None, "start").await.unwrap();
        // The turn changes one file and makes another.
        write(&repo.join("agent.txt"), "2");
        write(&repo.join("made/by-agent.txt"), "x");
        s.capture("s1", Some(&start), "end").await.unwrap();
        // After the turn the user changes their own file and makes one.
        write(&repo.join("user.txt"), "2");
        write(&repo.join("mine.txt"), "m");

        let ends = s.turn_ends("s1").await.unwrap();
        let end = ends.get(&start).cloned();
        assert!(end.is_some());
        let back = s
            .restore("s1", &start, &Scope::Turns(vec![(start.clone(), end)]))
            .await
            .unwrap();
        assert_eq!(back.paths, ["agent.txt", "made/by-agent.txt"]);
        assert_eq!(read(&repo.join("agent.txt")).unwrap(), "1");
        assert!(!repo.join("made").exists());
        assert_eq!(read(&repo.join("user.txt")).unwrap(), "2");
        assert_eq!(read(&repo.join("mine.txt")).unwrap(), "m");
    }

    #[tokio::test]
    async fn a_turn_lists_what_changed_between_its_start_and_its_end() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join("kept.txt"), "1");
        write(&repo.join("gone.txt"), "1");
        let first = s.capture("s1", None, "start").await.unwrap();
        write(&repo.join("kept.txt"), "2");
        std::fs::remove_file(repo.join("gone.txt")).unwrap();
        write(&repo.join("gen/out.rs"), "made by a command");
        s.capture("s1", Some(&first), "end").await.unwrap();
        // Between the turns the user changes a file: no turn lists it.
        write(&repo.join("user.txt"), "u");
        let second = s.capture("s1", None, "start").await.unwrap();
        // A turn still running has no end yet.
        write(&repo.join("later.txt"), "l");

        let turns = s.turn_changes("s1", &[&first, &second]).await.unwrap();
        assert_eq!(turns.len(), 1, "{turns:?}");
        let mut paths = turns[&first].clone();
        paths.sort();
        assert_eq!(paths, ["gen/out.rs", "gone.txt", "kept.txt"]);
    }

    #[tokio::test]
    async fn files_the_repository_excludes_locally_are_left_alone() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join(".git/info/exclude"), "local.env\n");
        let start = s.capture("s1", None, "start").await.unwrap();
        write(&repo.join("local.env"), "secret");
        write(&repo.join("made.txt"), "x");
        let back = s.restore("s1", &start, &since(&start)).await.unwrap();
        assert_eq!(back.paths, ["made.txt"]);
        assert_eq!(read(&repo.join("local.env")).unwrap(), "secret");
    }

    #[tokio::test]
    async fn a_lock_left_by_a_killed_git_does_not_stop_later_snapshots() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join("a.txt"), "1");
        s.capture("s1", None, "start").await.unwrap();
        std::fs::write(s.git_dir.join("index.lock"), b"").unwrap();
        write(&repo.join("a.txt"), "2");
        s.capture("s1", None, "start").await.unwrap();
    }

    #[tokio::test]
    async fn a_snapshot_waits_while_another_process_holds_the_store() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join("a.txt"), "1");
        s.capture("s1", None, "start").await.unwrap();
        // Another process's lock is a lock on another handle of the same file.
        let other = std::fs::OpenOptions::new()
            .write(true)
            .open(s.git_dir.join("codezal.lock"))
            .unwrap();
        other.lock().unwrap();
        let waiting = tokio::spawn({
            let s = s.clone();
            async move { s.capture("s1", None, "start").await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!waiting.is_finished(), "the snapshot did not wait");
        other.unlock().unwrap();
        assert!(waiting.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn snapshots_still_kept_survive_pruning() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join("a.txt"), "kept");
        let kept = s.capture("s1", None, "start").await.unwrap();
        // A snapshot from long ago: its ref is named after a day past the limit.
        write(&repo.join("a.txt"), "old");
        let old = s.capture("s1", None, "start").await.unwrap();
        let _held = s.lock().await.unwrap();
        let refs = s
            .git(&["for-each-ref", "--format=%(refname)", REFS], None)
            .await
            .unwrap();
        let old_ref = String::from_utf8_lossy(&refs)
            .lines()
            .find(|r| r.contains(&old))
            .unwrap()
            .to_string();
        let moved = format!("{REFS}20000101/{}", old_ref.splitn(4, '/').nth(3).unwrap());
        s.git(&["update-ref", &moved, &old], None).await.unwrap();
        s.git(&["update-ref", "-d", &old_ref], None).await.unwrap();
        // Nothing else holds the old tree: the index moves on.
        write(&repo.join("a.txt"), "kept");
        s.git(&["add", "-A"], None).await.unwrap();
        drop(_held);

        s.prune_if_due().await.unwrap();
        let has = |t: &str| {
            let t = t.to_string();
            let s = s.clone();
            async move {
                let _held = s.lock().await.unwrap();
                s.git(&["cat-file", "-e", &t], None).await.is_ok()
            }
        };
        assert!(has(&kept).await);
        assert!(!has(&old).await, "the old snapshot was pruned");
        let err = s.restore("s1", &old, &since(&old)).await.unwrap_err();
        assert!(err.contains("no longer kept"), "{err}");
    }

    #[tokio::test]
    async fn a_restore_that_fails_half_way_leaves_the_files_as_they_were() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join("changed.txt"), "1");
        let start = s.capture("s1", None, "start").await.unwrap();
        write(&repo.join("changed.txt"), "2");
        write(&repo.join("made.txt"), "x");
        write(&repo.join("folder/made.txt"), "y");
        // The snapshot's copy of changed.txt is lost, so the restore fails after it has deleted the new files.
        // A folder made read-only would not stop a run as root, which may delete in it all the same.
        let blob = std::process::Command::new("git")
            .args(["hash-object", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut git| {
                use std::io::Write;
                git.stdin.take().unwrap().write_all(b"1")?;
                git.wait_with_output()
            })
            .unwrap();
        let blob = String::from_utf8(blob.stdout).unwrap();
        let object = tmp
            .path()
            .join("store/objects")
            .join(&blob[..2])
            .join(blob[2..].trim());
        // Git writes its objects read-only, and Windows deletes no read-only file.
        let mut permissions = std::fs::metadata(&object).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&object, permissions).unwrap();
        std::fs::remove_file(&object).unwrap();
        let err = s.restore("s1", &start, &since(&start)).await.unwrap_err();
        assert!(err.contains("left as they were"), "{err}");
        assert_eq!(read(&repo.join("changed.txt")).unwrap(), "2");
        assert_eq!(read(&repo.join("made.txt")).unwrap(), "x");
        assert_eq!(read(&repo.join("folder/made.txt")).unwrap(), "y");
    }

    #[tokio::test]
    async fn names_with_wildcards_and_spaces_are_taken_as_they_are() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        // Windows allows no `*` in a name; `[ab]` is a pattern to git as well.
        let wild = if cfg!(windows) { "[ab]" } else { "*" };
        write(&repo.join(wild), "star");
        write(&repo.join("a b.txt"), "1");
        write(&repo.join("other.txt"), "keep");
        let first = s.capture("s1", None, "start").await.unwrap();
        write(&repo.join(wild), "changed");
        write(&repo.join("a b.txt"), "2");
        s.restore("s1", &first, &since(&first)).await.unwrap();
        assert_eq!(read(&repo.join(wild)).unwrap(), "star");
        assert_eq!(read(&repo.join("a b.txt")).unwrap(), "1");
        assert_eq!(read(&repo.join("other.txt")).unwrap(), "keep");
    }

    #[tokio::test]
    async fn the_changes_between_two_snapshots_and_a_file_in_one_can_be_read() {
        if !git_present() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (repo, s) = repo(tmp.path());
        write(&repo.join("kept.txt"), "same");
        write(&repo.join("edited.txt"), "before");
        write(&repo.join("gone.txt"), "bye");
        let start = s.capture("s1", None, "start").await.unwrap();
        write(&repo.join("edited.txt"), "after");
        write(&repo.join("new.txt"), "hello");
        std::fs::remove_file(repo.join("gone.txt")).unwrap();
        let end = s.capture("s1", Some(&start), "end").await.unwrap();
        let mut changed = s.changed(&start, &end).await.unwrap();
        changed.sort_by(|a, b| a.path.cmp(&b.path));
        let changed: Vec<(char, &str)> = changed
            .iter()
            .map(|c| (c.status, c.path.as_str()))
            .collect();
        assert_eq!(
            changed,
            [('M', "edited.txt"), ('D', "gone.txt"), ('A', "new.txt")]
        );
        assert_eq!(
            s.file(&start, "edited.txt", 100).await.unwrap().as_deref(),
            Some(&b"before"[..])
        );
        assert_eq!(
            s.file(&end, "edited.txt", 100).await.unwrap().as_deref(),
            Some(&b"after"[..])
        );
        assert_eq!(s.file(&end, "gone.txt", 100).await.unwrap(), None);
        // Too large to read: the caller is told there is nothing to show.
        assert_eq!(s.file(&end, "new.txt", 2).await.unwrap(), None);
    }

    #[test]
    fn only_a_repository_below_home_gets_a_store() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("app")).unwrap();
        std::fs::create_dir_all(tmp.path().join("plain")).unwrap();
        let home = tmp.path().join("codezal");
        let s = Snapshots::for_folder(&home, &repo.join("app"), None).unwrap();
        assert_eq!(s.work_tree(), real(&repo));
        assert!(s.git_dir.starts_with(home.join("snapshots")));
        assert!(Snapshots::for_folder(&home, &tmp.path().join("plain"), None).is_none());
        // A repository that is the home folder itself would take in everything there.
        assert!(Snapshots::for_folder(&home, &repo.join("app"), Some(&repo)).is_none());
        assert_eq!(fnv1a(b"abc"), 0xe71f_a219_0541_574b);
    }
}
