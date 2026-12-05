//! `/diff`: the working tree's changes against HEAD, read with git and shown in the transcript. It is for the
//! person, never sent to the model, and only reads: git runs without a shell, with optional locks off so it does
//! not even refresh the index, and with credential-like variables left out of its environment.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;

/// Lines of the diff shown; the rest is counted.
pub const MAX_LINES: usize = 2000;
/// Bytes of git's output read at most, so a huge diff (a generated file, a dump) cannot fill memory.
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// How long one git call may take.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What a line of the shown diff is, for its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `diff --git a/x b/x`: a file starts.
    File,
    /// The lines between a file's start and its first hunk: index, modes, renames, `---`/`+++`.
    Meta,
    /// `@@ -1,2 +1,3 @@`.
    Hunk,
    Added,
    Removed,
    Context,
    /// The heading of the untracked files.
    UntrackedHead,
    Untracked,
}

/// The diff as shown: its lines with their kinds, and what was left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub lines: Vec<(Kind, String)>,
    /// Lines past [`MAX_LINES`] that are not shown.
    pub more: usize,
    /// Set when git's output was longer than was read, so `more` is a lower bound.
    pub cut: bool,
}

impl Shown {
    /// The line under a diff that was cut short, if it was.
    pub fn footer(&self) -> Option<String> {
        match (self.more, self.cut) {
            (0, false) => None,
            (n, false) => Some(format!("… {n} more lines; run git diff to see all")),
            (n, true) => Some(format!("… over {n} more lines; run git diff to see all")),
        }
    }
}

/// What `/diff` found.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    Changes(Shown),
    /// Nothing to show, and why: no repository, no commit yet, no changes.
    Nothing(String),
    Failed(String),
}

/// The kinds of a diff's lines. A line is read by where it is: `--- a/x` before a file's first hunk is the file's
/// name, while in a hunk it is a removed line that started with `--`.
pub fn kinds(text: &str) -> Vec<(Kind, String)> {
    let mut in_hunk = false;
    text.lines()
        .map(|line| {
            let kind = if line.starts_with("diff --git ") || line.starts_with("diff --cc ") {
                in_hunk = false;
                Kind::File
            } else if line.starts_with("@@") {
                in_hunk = true;
                Kind::Hunk
            } else if !in_hunk {
                Kind::Meta
            } else if line.starts_with('+') {
                Kind::Added
            } else if line.starts_with('-') {
                Kind::Removed
            } else if line.starts_with('\\') {
                // "\ No newline at end of file"
                Kind::Meta
            } else {
                Kind::Context
            };
            (kind, line.to_string())
        })
        .collect()
}

/// The diff and the untracked files as shown: the first [`MAX_LINES`] lines, the rest counted.
pub fn shown(diff: &str, untracked: &[String], cut: bool) -> Shown {
    let mut lines = kinds(diff);
    if !untracked.is_empty() {
        lines.push((Kind::UntrackedHead, "untracked files".to_string()));
        lines.extend(
            untracked
                .iter()
                .map(|p| (Kind::Untracked, format!("  {p}"))),
        );
    }
    let more = lines.len().saturating_sub(MAX_LINES);
    lines.truncate(MAX_LINES);
    Shown { lines, more, cut }
}

/// Runs git with `args` in `dir`: what it printed (at most [`MAX_BYTES`], and whether there was more), or why it
/// failed.
async fn git(dir: &Path, args: &[&str]) -> Result<(String, bool), String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(["-c", "core.quotepath=off"])
        .args(args)
        .current_dir(dir)
        .env_clear()
        .envs(codezal_exec::scrubbed_env())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_PAGER", "cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("cannot run git: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("git gave no output")?;
    let mut stderr = child.stderr.take().ok_or("git gave no output")?;
    // Read on its own, so git never waits on a full error pipe while its output is read.
    let errors = tokio::spawn(async move {
        let mut err = Vec::new();
        let _ = stderr.read_to_end(&mut err).await;
        err
    });
    let run = async {
        let mut out = Vec::new();
        (&mut stdout)
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut out)
            .await
            .map_err(|e| format!("cannot read git's output: {e}"))?;
        let cut = out.len() > MAX_BYTES;
        if cut {
            // The rest is not wanted.
            out.truncate(MAX_BYTES);
            let _ = child.start_kill();
        }
        let status = child.wait().await.map_err(|e| format!("git failed: {e}"))?;
        if !cut && !status.success() {
            let err = errors.await.unwrap_or_default();
            return Err(String::from_utf8_lossy(&err).trim().to_string());
        }
        Ok((String::from_utf8_lossy(&out).into_owned(), cut))
    };
    tokio::time::timeout(TIMEOUT, run)
        .await
        .map_err(|_| format!("git did not answer within {} seconds", TIMEOUT.as_secs()))?
}

/// The changes of the repository `cwd` is in against HEAD, and its untracked files; under `path` only, when
/// given (a path or pattern as git takes it, relative to `cwd`).
pub async fn find(cwd: &Path, path: Option<&str>) -> Found {
    let top = match git(cwd, &["rev-parse", "--show-toplevel"]).await {
        Ok((top, _)) => top.trim().to_string(),
        Err(_) => return Found::Nothing("not in a git repository".into()),
    };
    if git(cwd, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .await
        .is_err()
    {
        return Found::Nothing("no commit yet, so nothing to compare with".into());
    }
    // Without a path, from the top, so the untracked files of the whole repository are listed as the diff is.
    let dir = if path.is_some() { cwd } else { Path::new(&top) };
    let mut diff_args = vec![
        "--no-pager",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "HEAD",
    ];
    let mut untracked_args = vec!["ls-files", "--others", "--exclude-standard", "--full-name"];
    if let Some(p) = path {
        diff_args.extend(["--", p]);
        untracked_args.extend(["--", p]);
    }
    let (diff, cut) = match git(dir, &diff_args).await {
        Ok(d) => d,
        Err(e) => return Found::Failed(format!("git diff failed: {e}")),
    };
    let untracked: Vec<String> = match git(dir, &untracked_args).await {
        Ok((list, _)) => list.lines().map(str::to_string).collect(),
        Err(e) => return Found::Failed(format!("git ls-files failed: {e}")),
    };
    if diff.trim().is_empty() && untracked.is_empty() {
        return Found::Nothing(match path {
            Some(p) => format!("no changes in {p} against HEAD"),
            None => "no changes against HEAD".into(),
        });
    }
    Found::Changes(shown(&diff, &untracked, cut))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs
index 1111111..2222222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,3 +1,3 @@
 keep
--- a comment that was removed
-old
+new
\\ No newline at end of file
diff --git a/b.txt b/b.txt
new file mode 100644
--- /dev/null
+++ b/b.txt
@@ -0,0 +1 @@
+hello
";

    #[test]
    fn lines_are_read_by_where_they_are() {
        let k: Vec<Kind> = kinds(DIFF).into_iter().map(|(k, _)| k).collect();
        use Kind::*;
        assert_eq!(
            k,
            [
                File, Meta, Meta, Meta, Hunk, Context, Removed, Removed, Added, Meta, File, Meta,
                Meta, Meta, Hunk, Added
            ]
        );
    }

    #[test]
    fn untracked_files_follow_and_a_long_diff_is_cut_and_counted() {
        let s = shown(DIFF, &["new dir/c.txt".into()], false);
        assert_eq!(
            s.lines[s.lines.len() - 2],
            (Kind::UntrackedHead, "untracked files".into())
        );
        assert_eq!(
            s.lines.last().unwrap(),
            &(Kind::Untracked, "  new dir/c.txt".into())
        );
        assert_eq!(s.footer(), None);
        let long: String = (0..MAX_LINES + 5).map(|i| format!("+{i}\n")).collect();
        let s = shown(&format!("@@ -0,0 +1 @@\n{long}"), &[], false);
        assert_eq!(s.lines.len(), MAX_LINES);
        assert_eq!(s.more, 6);
        assert_eq!(
            s.footer().unwrap(),
            "… 6 more lines; run git diff to see all"
        );
        assert!(shown(&long, &[], true)
            .footer()
            .unwrap()
            .starts_with("… over 5 more lines"));
    }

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
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    #[tokio::test]
    async fn the_working_tree_is_compared_with_head() {
        if !have_git() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        assert_eq!(
            find(repo, None).await,
            Found::Nothing("not in a git repository".into())
        );
        run(repo, &["init", "-q"]);
        assert!(
            matches!(find(repo, None).await, Found::Nothing(why) if why.starts_with("no commit"))
        );
        std::fs::create_dir(repo.join("sub")).unwrap();
        std::fs::write(repo.join("sub/a.txt"), "one\n").unwrap();
        run(repo, &["add", "."]);
        run(repo, &["commit", "-q", "-m", "first"]);
        assert_eq!(
            find(repo, None).await,
            Found::Nothing("no changes against HEAD".into())
        );

        std::fs::write(repo.join("sub/a.txt"), "two\n").unwrap();
        std::fs::write(repo.join("ü.txt"), "new\n").unwrap();
        // From a folder below the top, the whole repository's changes, named from the top.
        let Found::Changes(s) = find(&repo.join("sub"), None).await else {
            panic!("no changes found");
        };
        assert!(s
            .lines
            .contains(&(Kind::File, "diff --git a/sub/a.txt b/sub/a.txt".into())));
        assert!(s.lines.contains(&(Kind::Removed, "-one".into())));
        assert!(s.lines.contains(&(Kind::Added, "+two".into())));
        assert_eq!(
            s.lines.last().unwrap(),
            &(Kind::Untracked, "  ü.txt".into())
        );
        // A path keeps to what is under it.
        let Found::Changes(s) = find(repo, Some("ü.txt")).await else {
            panic!("no changes found");
        };
        assert_eq!(
            s.lines,
            [
                (Kind::UntrackedHead, "untracked files".into()),
                (Kind::Untracked, "  ü.txt".into())
            ]
        );
        assert_eq!(
            find(repo, Some("missing")).await,
            Found::Nothing("no changes in missing against HEAD".into())
        );
    }
}
