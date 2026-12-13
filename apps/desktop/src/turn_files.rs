//! The files a turn changed whatever changed them, for the list under it.
//!
//! The agent tells of the files its edit tools write, each with its text before and after, but not of those its
//! commands write. So the folder's repository is kept in a snapshot (see [`codezal_snapshot`]) before a message
//! goes and again when its turn ends, and the files that differ between the two are added to the list.
//!
//! Another chat or the person may change files in the same folder meanwhile, and those differ too. A file counts
//! as the turn's own only when it was last written or moved while one of the turn's calls ran (a command, an
//! edit, a subagent), as the call's news arrived: its modification time, or its status change time, which a
//! moved or copied file gets though it keeps its old modification time. A deleted file keeps no time, so the
//! folder it was in stands for it. What another chat changes while none of this chat's calls runs is left out,
//! and what it changes while one runs still counts. A file this chat's command wrote and another chat wrote again
//! later in the turn is left out, and so is what a command left running in the background writes after its call
//! ended. The calls' times are taken here, where the agent's news arrives, and not where the window draws it,
//! which may fall behind while the window is hidden.
//!
//! A chat opened again is replayed without times, so each turn's list is kept in `desktop-turns/<session>.json`
//! of codezal's home, by the id of the turn's last call, which the replay brings back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use codezal_protocol::{
    SessionNotification, SessionUpdate, ToolCallContent, ToolCallStatus, ToolKind,
};
use codezal_snapshot::Snapshots;
use serde_json::{Value, json};

/// How long the message waits for the snapshot before it: past this it goes without one, and its turn lists
/// only what the edit tools tell. The snapshot still finishes out of sight, so the next one, which finds git's
/// index ready, is quicker.
const START_BUDGET: Duration = Duration::from_secs(5);

/// After this many snapshots in a row took too long in one repository, its turns are no longer watched while the
/// window runs: each message would wait for nothing.
const MOST_SLOW: u32 = 2;

/// How many changed files are looked at, so a turn that changed a whole tree does not read all of it.
const MOST_FILES: usize = 300;

/// How long the turn's end waits for the snapshot after it and the reading of what changed.
const END_BUDGET: Duration = Duration::from_secs(10);

/// A file larger than this is not read: its diff would not be read either.
const LARGEST: u64 = 1 << 20;

/// How far before a call's first news and after its end a write still counts as the call's: the news of a call
/// is sent as it starts, and its end comes over a pipe after the call's last write.
const BEFORE_MS: i64 = 1_000;
const AFTER_MS: i64 = 2_000;

/// When one call of a turn ran, by the agent's news of it.
#[derive(Debug, Clone, PartialEq)]
struct Span {
    call: String,
    kind: Option<ToolKind>,
    from: i64,
    /// None while it runs.
    to: Option<i64>,
    /// The files its edit tool told of, which the agent's own list already has.
    told: Vec<String>,
}

/// The calls of each session whose turn is watched.
static WATCHED: LazyLock<Mutex<HashMap<String, Vec<Span>>>> = LazyLock::new(Default::default);

/// How many snapshots in a row took too long, by repository.
static SLOW: LazyLock<Mutex<HashMap<PathBuf, u32>>> = LazyLock::new(Default::default);

/// A turn being watched: the store and the snapshot taken before its message.
pub struct Watch {
    session: String,
    cwd: PathBuf,
    snaps: Snapshots,
    key: String,
    start: String,
}

/// What a file was at one end of the turn.
#[derive(Debug, Clone, PartialEq)]
enum Content {
    Absent,
    Text(String),
    /// Binary, or too large to read.
    Unreadable,
}

/// A file that differs between the turn's two snapshots.
#[derive(Debug, Clone, PartialEq)]
struct Changed {
    /// Relative to the repository's folder, as the snapshots name it.
    rel: String,
    /// As the agent writes paths: under the chat's folder as it was given.
    path: String,
    /// git's letter: `A` made, `D` deleted, anything else changed.
    status: char,
    /// When it was last written and when it last changed otherwise (moved, copied), in milliseconds since 1970;
    /// for a deleted file, those of the folder it was in.
    times: Vec<i64>,
    /// What it was before the turn and after, read once it is known to be the turn's own.
    old: Content,
    new: Content,
}

fn now_ms() -> i64 {
    crate::host::now_ms()
}

/// Notes the agent's news of a call, for a session whose turn is watched.
pub fn saw(n: &SessionNotification) {
    let Ok(mut watched) = WATCHED.lock() else {
        return;
    };
    let Some(spans) = watched.get_mut(&n.session_id) else {
        return;
    };
    note(spans, &n.update, now_ms());
}

fn note(spans: &mut Vec<Span>, update: &SessionUpdate, now: i64) {
    let (id, kind, status, content) = match update {
        SessionUpdate::ToolCall(c) => (&c.tool_call_id, c.kind, c.status, Some(&c.content)),
        SessionUpdate::ToolCallUpdate(u) => (&u.tool_call_id, u.kind, u.status, u.content.as_ref()),
        _ => return,
    };
    let at = match spans.iter().position(|s| &s.call == id) {
        Some(at) => at,
        None => {
            spans.push(Span {
                call: id.clone(),
                kind,
                from: now,
                to: None,
                told: Vec::new(),
            });
            spans.len() - 1
        }
    };
    let Some(span) = spans.get_mut(at) else {
        return;
    };
    span.kind = kind.or(span.kind);
    if matches!(
        status,
        Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
    ) {
        span.to = Some(now);
    }
    for c in content.into_iter().flatten() {
        if let ToolCallContent::Diff { path, .. } = c
            && !span.told.contains(path)
        {
            span.told.push(path.clone());
        }
    }
}

/// Starts watching the turn `session` is about to run in folder `cwd`: a snapshot of its repository, taken before
/// the message goes. None outside a repository, or when the snapshot failed or took too long.
pub async fn begin(session: &str, cwd: &str) -> Option<Watch> {
    let home = crate::sidebar::saved::home()?;
    let user = codezal_store::home_dir();
    let snaps = Snapshots::for_folder(&home, Path::new(cwd), user.as_deref())?;
    let root = snaps.work_tree().to_path_buf();
    if SLOW.lock().ok()?.get(&root).copied().unwrap_or(0) >= MOST_SLOW {
        return None;
    }
    // The window's snapshots are kept apart from those Codezal's sessions go back to.
    let key = format!("window-{}", safe(session));
    let taking = {
        let (snaps, key) = (snaps.clone(), key.clone());
        tokio::spawn(async move { snaps.capture(&key, None, "start").await })
    };
    let start = match tokio::time::timeout(START_BUDGET, taking).await {
        Ok(Ok(Ok(start))) => {
            if let Ok(mut slow) = SLOW.lock() {
                slow.remove(&root);
            }
            start
        }
        Ok(_) => return None,
        Err(_) => {
            if let Ok(mut slow) = SLOW.lock() {
                *slow.entry(root).or_default() += 1;
            }
            return None;
        }
    };
    if let Ok(mut watched) = WATCHED.lock() {
        watched.insert(session.to_owned(), Vec::new());
    }
    Some(Watch {
        session: session.to_owned(),
        cwd: PathBuf::from(cwd),
        snaps,
        key,
        start,
    })
}

/// The turn ended: the files it changed that its edit tools did not tell of, each as the list under the turn
/// draws it. They are kept for the chat's next opening too.
pub async fn finish(w: Watch) -> Vec<Value> {
    let spans = WATCHED
        .lock()
        .ok()
        .and_then(|mut watched| watched.remove(&w.session))
        .unwrap_or_default();
    let ended = now_ms();
    let deadline = tokio::time::Instant::now() + END_BUDGET;
    let Ok(Some((end, changed))) = tokio::time::timeout_at(deadline, changed(&w)).await else {
        return Vec::new();
    };
    let mine = ours(&spans, ended, changed);
    let files: Vec<Value> = read_texts(&w, &end, mine, deadline)
        .await
        .iter()
        .filter_map(entry)
        .collect();
    if let Some(last) = spans.last().filter(|_| !files.is_empty()) {
        keep(&w.session, &last.call, &files);
    }
    // Snapshots older than the store keeps are dropped once a day, here as in Codezal's own sessions, so a store
    // only the window uses does not grow for good.
    let snaps = w.snaps.clone();
    tokio::spawn(async move {
        if let Err(e) = snaps.prune_if_due().await {
            eprintln!("codezal-desktop: could not drop old snapshots: {e}");
        }
    });
    files
}

/// The snapshot at the turn's end, and the files that differ from the one before it, with their times.
async fn changed(w: &Watch) -> Option<(String, Vec<Changed>)> {
    let end = w.snaps.capture(&w.key, Some(&w.start), "end").await.ok()?;
    if end == w.start {
        return Some((end, Vec::new()));
    }
    let root = w.snaps.work_tree().to_path_buf();
    // Paths go under the folder as the chat was given it, as the agent's own do.
    let real_cwd = std::fs::canonicalize(&w.cwd).unwrap_or_else(|_| w.cwd.clone());
    let mut out = Vec::new();
    for c in w
        .snaps
        .changed(&w.start, &end)
        .await
        .ok()?
        .into_iter()
        .take(MOST_FILES)
    {
        let full = root.join(&c.path);
        let times = if c.status == 'D' {
            // The nearest folder still there: deleting the file changed it.
            full.ancestors()
                .skip(1)
                .take_while(|d| d.starts_with(&root))
                .find_map(times)
                .unwrap_or_default()
        } else {
            times(&full).unwrap_or_default()
        };
        let shown = match full.strip_prefix(&real_cwd) {
            Ok(rest) => w.cwd.join(rest),
            Err(_) => full,
        };
        out.push(Changed {
            rel: c.path,
            path: shown.to_string_lossy().into_owned(),
            status: c.status,
            times,
            old: Content::Absent,
            new: Content::Absent,
        });
    }
    Some((end, out))
}

/// When the file or folder at `path` was last written and last changed otherwise, in milliseconds since 1970.
fn times(path: &Path) -> Option<Vec<i64>> {
    let meta = std::fs::metadata(path).ok()?;
    let ms = |t: std::time::SystemTime| {
        t.duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis() as i64)
    };
    let mut out: Vec<i64> = meta.modified().ok().and_then(ms).into_iter().collect();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        out.push(meta.ctime() * 1000 + meta.ctime_nsec() / 1_000_000);
    }
    Some(out)
}

/// The files' text before the turn and after, from its two snapshots, as far as `deadline` allows: a file not
/// read by then is left out.
async fn read_texts(
    w: &Watch,
    end: &str,
    files: Vec<Changed>,
    deadline: tokio::time::Instant,
) -> Vec<Changed> {
    let mut out = Vec::new();
    for mut c in files {
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        if c.status != 'A' {
            c.old = text(w.snaps.file(&w.start, &c.rel, LARGEST).await);
        }
        if c.status != 'D' {
            c.new = text(w.snaps.file(end, &c.rel, LARGEST).await);
        }
        out.push(c);
    }
    out
}

fn text(read: Result<Option<Vec<u8>>, String>) -> Content {
    match read {
        Ok(Some(bytes)) => String::from_utf8(bytes).map_or(Content::Unreadable, Content::Text),
        _ => Content::Unreadable,
    }
}

/// The changed files the turn's own calls wrote, as near as their times tell, less those its edit tools told of.
fn ours(spans: &[Span], ended: i64, changed: Vec<Changed>) -> Vec<Changed> {
    let windows: Vec<(i64, i64)> = spans
        .iter()
        .filter(|s| {
            !matches!(
                s.kind,
                Some(ToolKind::Read | ToolKind::Search | ToolKind::Fetch | ToolKind::SwitchMode)
            )
        })
        .map(|s| (s.from - BEFORE_MS, s.to.unwrap_or(ended) + AFTER_MS))
        .collect();
    let told: Vec<&str> = spans
        .iter()
        .flat_map(|s| s.told.iter().map(String::as_str))
        .collect();
    changed
        .into_iter()
        .filter(|c| !told.iter().any(|t| same_file(t, &c.path)))
        .filter(|c| {
            c.times
                .iter()
                .any(|t| windows.iter().any(|(from, to)| (*from..=*to).contains(t)))
        })
        .collect()
}

/// Whether two paths name one file, links followed where the file is still there.
pub fn same_file(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// One changed file as the list under a turn draws it: its patch and how many lines came and went. A binary file
/// or one too large to read is left out, as the list shows no file without a line changed.
fn entry(c: &Changed) -> Option<Value> {
    let (old, status) = match (&c.old, c.status) {
        (Content::Absent, _) => ("", "added"),
        (Content::Text(t), 'D') => (t.as_str(), "deleted"),
        (Content::Text(t), _) => (t.as_str(), "modified"),
        (Content::Unreadable, _) => return None,
    };
    let new = match &c.new {
        Content::Absent => "",
        Content::Text(t) => t.as_str(),
        Content::Unreadable => return None,
    };
    let diff = rune_kit::diff::FileDiff::from_texts(&c.path, old, new);
    (diff.additions() + diff.deletions() > 0).then(|| {
        json!({
            "file": c.path,
            "patch": diff.patch(),
            "additions": diff.additions(),
            "deletions": diff.deletions(),
            "status": status,
        })
    })
}

/// A name made of letters, digits, `-` and `_` only, for a ref or a file.
fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn kept_path(session: &str) -> Option<PathBuf> {
    Some(
        crate::sidebar::saved::home()?
            .join("desktop-turns")
            .join(format!("{}.json", safe(session))),
    )
}

/// The lists kept for chat `session`'s turns, by the id of each turn's last call.
pub fn kept(session: &str) -> HashMap<String, Vec<Value>> {
    kept_path(session).map(|p| read(&p)).unwrap_or_default()
}

fn read(path: &Path) -> HashMap<String, Vec<Value>> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Drops what was kept for chat `session`, which is deleted.
pub fn forget(session: &str) {
    if let Some(path) = kept_path(session) {
        let _ = std::fs::remove_file(path);
    }
}

fn keep(session: &str, call: &str, files: &[Value]) {
    let Some(path) = kept_path(session) else {
        return;
    };
    let mut all = read(&path);
    all.insert(call.to_owned(), files.to_vec());
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, serde_json::to_vec(&all).unwrap_or_default()));
    if let Err(e) = written {
        eprintln!("codezal-desktop: could not keep the files a turn changed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(call: &str, kind: ToolKind, from: i64, to: i64) -> Span {
        Span {
            call: call.into(),
            kind: Some(kind),
            from,
            to: Some(to),
            told: Vec::new(),
        }
    }

    fn changed(path: &str, status: char, times: &[i64]) -> Changed {
        Changed {
            rel: path.trim_start_matches("/p/").into(),
            path: path.into(),
            status,
            times: times.to_vec(),
            old: if status == 'A' {
                Content::Absent
            } else {
                Content::Text("a\n".into())
            },
            new: if status == 'D' {
                Content::Absent
            } else {
                Content::Text("b\n".into())
            },
        }
    }

    fn paths(c: &[Changed]) -> Vec<&str> {
        c.iter().map(|c| c.path.as_str()).collect()
    }

    #[test]
    fn a_file_written_while_a_command_ran_is_the_turn_s_and_one_written_between_calls_is_not() {
        let spans = [span("c1", ToolKind::Execute, 10_000, 12_000)];
        let found = ours(
            &spans,
            20_000,
            vec![
                changed("/p/by_command.rs", 'M', &[11_000]),
                changed("/p/by_another_chat.rs", 'M', &[16_000, 16_000]),
            ],
        );
        assert_eq!(paths(&found), ["/p/by_command.rs"]);
    }

    #[test]
    fn a_file_moved_while_a_command_ran_counts_by_its_status_change_though_it_keeps_its_old_time() {
        let spans = [span("c1", ToolKind::Execute, 10_000, 12_000)];
        let found = ours(
            &spans,
            20_000,
            vec![changed("/p/moved.rs", 'A', &[500, 11_000])],
        );
        assert_eq!(paths(&found), ["/p/moved.rs"]);
    }

    #[test]
    fn reading_is_not_a_call_that_writes() {
        let spans = [span("c1", ToolKind::Read, 10_000, 12_000)];
        assert!(ours(&spans, 20_000, vec![changed("/p/a.rs", 'M', &[11_000])]).is_empty());
    }

    #[test]
    fn a_call_still_running_at_the_end_counts_until_the_end() {
        let spans = [Span {
            to: None,
            ..span("c1", ToolKind::Execute, 10_000, 0)
        }];
        let found = ours(&spans, 20_000, vec![changed("/p/late.rs", 'M', &[19_000])]);
        assert_eq!(paths(&found), ["/p/late.rs"]);
    }

    #[test]
    fn a_file_the_edit_tool_told_of_is_left_to_its_own_diff() {
        let spans = [Span {
            told: vec!["/p/edited.rs".into()],
            ..span("c1", ToolKind::Edit, 10_000, 12_000)
        }];
        assert!(
            ours(
                &spans,
                20_000,
                vec![changed("/p/edited.rs", 'M', &[11_000])]
            )
            .is_empty()
        );
    }

    #[test]
    fn a_deleted_file_counts_by_the_time_of_the_folder_it_was_in() {
        let spans = [span("c1", ToolKind::Execute, 10_000, 12_000)];
        let found = ours(
            &spans,
            20_000,
            vec![
                changed("/p/deleted_by_the_command.rs", 'D', &[11_000]),
                changed("/p/deleted_by_another_chat.rs", 'D', &[17_000]),
            ],
        );
        assert_eq!(paths(&found), ["/p/deleted_by_the_command.rs"]);
    }

    #[test]
    fn calls_are_timed_from_their_first_news_to_their_end_with_the_files_their_edits_told_of() {
        let mut spans = Vec::new();
        let call: SessionUpdate = serde_json::from_str(
            r#"{"sessionUpdate":"tool_call","toolCallId":"c1","title":"Edit","kind":"edit","status":"pending","content":[{"type":"diff","path":"/p/a.rs","oldText":"a","newText":"b"}]}"#,
        )
        .unwrap();
        let done: SessionUpdate = serde_json::from_str(
            r#"{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed"}"#,
        )
        .unwrap();
        note(&mut spans, &call, 5);
        note(&mut spans, &done, 9);
        assert_eq!(
            spans,
            [Span {
                told: vec!["/p/a.rs".into()],
                ..span("c1", ToolKind::Edit, 5, 9)
            }]
        );
    }

    #[test]
    fn a_made_a_changed_and_a_deleted_file_each_list_with_their_lines() {
        let e = |status| entry(&changed("/p/a.rs", status, &[])).unwrap();
        assert_eq!(
            (e('A')["status"].clone(), e('A')["additions"].clone()),
            (json!("added"), json!(1))
        );
        assert_eq!(e('M')["status"], "modified");
        assert_eq!(
            (e('D')["status"].clone(), e('D')["deletions"].clone()),
            (json!("deleted"), json!(1))
        );
        let binary = Changed {
            new: Content::Unreadable,
            ..changed("/p/logo.png", 'M', &[])
        };
        assert_eq!(entry(&binary), None);
    }

    /// A repository made with `git init` in a folder of its own under the system's temporary one.
    fn repo(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("codezal-turn-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .arg(&dir)
                .status()
                .unwrap()
                .success()
        );
        codezal_snapshot::real(&dir)
    }

    #[tokio::test]
    async fn the_files_a_command_changed_are_read_from_the_snapshots_at_both_ends() {
        let dir = repo("both-ends");
        let store = dir.with_extension("store");
        std::fs::write(dir.join("edited.txt"), "one\n").unwrap();
        std::fs::write(dir.join("gone.txt"), "bye\n").unwrap();
        std::fs::write(dir.join("old_name.txt"), "moved\n").unwrap();
        let snaps = Snapshots::for_folder(&store, &dir, None).unwrap();
        let start = snaps.capture("window-t", None, "start").await.unwrap();
        let w = Watch {
            session: "t".into(),
            cwd: dir.clone(),
            snaps,
            key: "window-t".into(),
            start,
        };
        let ran_from = now_ms();
        std::fs::write(dir.join("edited.txt"), "two\n").unwrap();
        std::fs::write(dir.join("made.txt"), "new\n").unwrap();
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        // As `mv` does: the file keeps its old time of writing.
        let long_ago = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(dir.join("old_name.txt"))
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        std::fs::rename(dir.join("old_name.txt"), dir.join("new_name.txt")).unwrap();
        let spans = [span("c1", ToolKind::Execute, ran_from, now_ms())];
        let (end, all) = super::changed(&w).await.unwrap();
        let mine = ours(&spans, now_ms(), all);
        let deadline = tokio::time::Instant::now() + END_BUDGET;
        let mut found = read_texts(&w, &end, mine, deadline).await;
        found.sort_by(|a, b| a.path.cmp(&b.path));
        let path = |f: &str| dir.join(f).to_string_lossy().into_owned();
        assert_eq!(
            found
                .iter()
                .map(|c| (c.path.clone(), c.status))
                .collect::<Vec<_>>(),
            [
                (path("edited.txt"), 'M'),
                (path("gone.txt"), 'D'),
                (path("made.txt"), 'A'),
                (path("new_name.txt"), 'A'),
                (path("old_name.txt"), 'D'),
            ]
        );
        let entries: Vec<Value> = found.iter().filter_map(entry).collect();
        assert!(entries[0]["patch"].as_str().unwrap().contains("-one\n+two"));
        assert_eq!(entries[1]["status"], "deleted");
        assert_eq!(entries[2]["status"], "added");
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&store).unwrap();
    }
}
