//! Sessions on disk: one JSON Lines file per session under `<home>/sessions/<id>.jsonl`.
//!
//! A session's file is made by its first record, not when the session starts: a session closed before anything
//! happened in it leaves nothing behind, so starting the terminal UI and leaving does not add to the list.
//!
//! Files are appended to, so a crash loses at most the line being written; a broken last line is skipped on
//! load. Compaction writes the file anew with only the history it kept, through a temporary file renamed over the
//! old one, so a long session's file does not grow without end and a crash leaves one version or the other whole.
//! Files from before that hold `replace` records, which are still read. Nothing secret is written here: provider
//! headers and MCP server headers stay in memory.

mod archive;
mod summaries;

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use anyhow::{bail, Context, Result};
use codezal_providers::Item;
use serde::{Deserialize, Serialize};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Record {
    Meta {
        id: String,
        cwd: PathBuf,
        #[serde(rename = "createdAt")]
        created_at: String,
        version: u32,
        /// The session that started this one as a subagent. Such sessions are kept so they can be continued,
        /// but are left out of the list: they belong to their parent's conversation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        /// The agent a subagent session runs as, so that continuing it later keeps its tools and instructions.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        /// The session this one was branched from: it began as a copy of that conversation up to one of its
        /// messages. Unlike a subagent's, it is listed, and stays when the other is deleted.
        #[serde(rename = "branchOf", default, skip_serializing_if = "Option::is_none")]
        branch_of: Option<String>,
    },
    Item {
        item: Item,
    },
    Title {
        title: String,
    },
    /// Replaces every item before it. Written by compaction in earlier versions; still read.
    Replace {
        items: Vec<Item>,
    },
    /// What the session has cost so far, in US dollars; the last one counts.
    Spent {
        usd: f64,
    },
    /// The session is a side chat of session `of`: a read-only copy of that conversation to ask about it
    /// without touching it, left out of the list. `None` once it was made a session of its own. The last one
    /// counts.
    Side {
        of: Option<String>,
    },
    /// The session's standing goal (`/goal`), or `None` once it has ended; the last one counts.
    Goal {
        goal: Option<Goal>,
    },
}

/// A goal the model keeps working toward over its turns until it says it is done or blocked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub text: String,
    /// Turns the model was sent back to the goal; the first run toward it is 0.
    pub iter: u32,
    pub max_iter: u32,
    #[serde(default)]
    pub paused: bool,
}

#[derive(Debug, Clone)]
pub struct SessionData {
    pub id: String,
    pub cwd: PathBuf,
    pub created_at: String,
    pub parent: Option<String>,
    pub agent: Option<String>,
    pub branch_of: Option<String>,
    pub title: Option<String>,
    pub items: Vec<Item>,
    /// What the session has cost so far, in US dollars, as its last `spent` record says.
    pub spent: f64,
    /// The goal still standing, as the last `goal` record says.
    pub goal: Option<Goal>,
    /// The session this one is a side chat of, as the last `side` record says.
    pub side_of: Option<String>,
    pub updated_at: SystemTime,
    /// Lines that could not be read (1-based): cut short by a crash, damaged, or from a newer version.
    pub skipped_lines: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub updated_at: SystemTime,
    pub branch_of: Option<String>,
    /// Kept out of the usual list until taken back out; see [`Store::set_archived`].
    pub archived: bool,
}

/// What [`header`] reads.
#[derive(Default)]
struct Header {
    meta: Option<Record>,
    title: Option<String>,
    spent: Option<f64>,
    /// The last `goal` record's goal; `None` without one.
    goal: Option<Option<Goal>>,
    /// The last `side` record's session.
    side_of: Option<String>,
    /// The file holds some history: an item, or a non-empty `replace` record.
    has_items: bool,
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    /// The meta records of sessions started and not yet written, by id. The first record a session writes puts its
    /// meta record before it.
    unsaved: Arc<Mutex<HashMap<String, Record>>>,
    /// Held while the archive marks are read and written again, so two changes at once both stay.
    marks: Arc<Mutex<()>>,
}

/// The user's home folder: `HOME` when it is set (as on Unix, and in Git for Windows' bash), else the profile
/// folder the system reports (`USERPROFILE` on Windows).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
}

/// `CODEZAL_HOME`, or `~/.codezal`.
pub fn default_home() -> PathBuf {
    if let Some(h) = std::env::var_os("CODEZAL_HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codezal")
}

/// Session ids become file names, so only a safe alphabet is accepted.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

impl Store {
    pub fn open(home: &Path) -> Result<Store> {
        private_dir(home)?;
        let dir = home.join("sessions");
        private_dir(&dir)?;
        Ok(Store {
            dir,
            unsaved: Default::default(),
            marks: Default::default(),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        if !valid_id(id) {
            bail!("invalid session id");
        }
        Ok(self.dir.join(format!("{id}.jsonl")))
    }

    /// Whether session `id` was started: written, or started here and not written yet.
    pub fn exists(&self, id: &str) -> bool {
        self.path(id).is_ok_and(|p| p.exists()) || self.unsaved().contains_key(id)
    }

    fn unsaved(&self) -> MutexGuard<'_, HashMap<String, Record>> {
        self.unsaved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a session. Its file is written with its first record, so a session that never gets one leaves no
    /// file. A subagent's names the session that started it and the agent it runs as.
    pub fn create(
        &self,
        id: &str,
        cwd: &Path,
        parent: Option<&str>,
        agent: Option<&str>,
    ) -> Result<()> {
        let path = self.path(id)?;
        let mut unsaved = self.unsaved();
        if path.exists() || unsaved.contains_key(id) {
            bail!("session {id} already exists");
        }
        let meta = Record::Meta {
            id: id.into(),
            cwd: cwd.into(),
            created_at: chrono::Utc::now().to_rfc3339(),
            version: FORMAT_VERSION,
            parent: parent.map(str::to_string),
            agent: agent.map(str::to_string),
            branch_of: None,
        };
        unsaved.insert(id.into(), meta);
        Ok(())
    }

    /// Forgets a session started here that was never written; one that was is left as it is.
    pub fn discard_unsaved(&self, id: &str) {
        self.unsaved().remove(id);
    }

    /// Starts session `id` as a branch of session `from`, with `items` as its history and the title `from` has.
    /// The file is written whole before it appears, so a branch is never listed half made.
    pub fn branch(&self, from: &str, id: &str, items: &[Item]) -> Result<()> {
        let path = self.path(id)?;
        if path.exists() {
            bail!("session {id} already exists");
        }
        let origin = self.path(from)?;
        let file = File::open(&origin).with_context(|| format!("opening {}", origin.display()))?;
        let Header {
            meta: Some(Record::Meta { cwd, .. }),
            title,
            ..
        } = header(file)
        else {
            bail!("{} has no meta record", origin.display());
        };
        let meta = Record::Meta {
            id: id.into(),
            cwd,
            created_at: chrono::Utc::now().to_rfc3339(),
            version: FORMAT_VERSION,
            parent: None,
            agent: None,
            branch_of: Some(from.into()),
        };
        let records = std::iter::once(meta)
            .chain(title.map(|title| Record::Title { title }))
            .chain(items.iter().cloned().map(|item| Record::Item { item }));
        self.write_whole(id, records)
    }

    /// Starts session `id` as a side chat of session `from`, with `items` as its history and `title`. The file is
    /// written whole before it appears.
    pub fn side(&self, from: &str, id: &str, items: &[Item], title: &str) -> Result<()> {
        let path = self.path(id)?;
        if path.exists() {
            bail!("session {id} already exists");
        }
        let origin = self.path(from)?;
        let file = File::open(&origin).with_context(|| format!("opening {}", origin.display()))?;
        let Header {
            meta: Some(Record::Meta { cwd, .. }),
            ..
        } = header(file)
        else {
            bail!("{} has no meta record", origin.display());
        };
        let meta = Record::Meta {
            id: id.into(),
            cwd,
            created_at: chrono::Utc::now().to_rfc3339(),
            version: FORMAT_VERSION,
            parent: None,
            agent: None,
            branch_of: None,
        };
        let records = [
            meta,
            Record::Title {
                title: title.into(),
            },
            Record::Side {
                of: Some(from.into()),
            },
        ]
        .into_iter()
        .chain(items.iter().cloned().map(|item| Record::Item { item }));
        self.write_whole(id, records)
    }

    /// The side chats of session `id`.
    pub fn sides_of(&self, id: &str) -> Vec<String> {
        summaries::scan(&self.dir)
            .map(|all| {
                all.into_iter()
                    .filter(|(_, e)| e.side_of.as_deref() == Some(id))
                    .map(|(child, _)| child)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The session `id` was branched from, if it is a branch.
    pub fn branch_of(&self, id: &str) -> Option<String> {
        self.summary(id).ok().flatten()?.0.branch_of
    }

    /// Appends records to session `id`'s file. The first of a session started here makes the file, its meta record
    /// written first in the same write; the lock is held until then, so no other record can come before it.
    pub fn append(&self, id: &str, records: &[Record]) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let mut unsaved = self.unsaved();
        let Some(meta) = unsaved.remove(id) else {
            drop(unsaved);
            return self.append_lines(id, records, false);
        };
        let r = self.append_lines(id, std::iter::once(&meta).chain(records), true);
        if r.is_err() {
            unsaved.insert(id.into(), meta);
        }
        r
    }

    /// Appends to the file, made only for a session's first records: a record for one deleted, or closed before
    /// it was written, must not leave a file without a meta record that no list shows and nothing can delete.
    fn append_lines<'a>(
        &self,
        id: &str,
        records: impl IntoIterator<Item = &'a Record>,
        first: bool,
    ) -> Result<()> {
        let path = self.path(id)?;
        let mut opts = OpenOptions::new();
        opts.create(first).append(true).read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut buf = Vec::new();
        // A line a crash cut short has no end: written right after it, the next record would be lost with it.
        if !ends_a_line(&mut f)? {
            buf.push(b'\n');
        }
        for r in records {
            serde_json::to_writer(&mut buf, r)?;
            buf.push(b'\n');
        }
        f.write_all(&buf)?;
        Ok(())
    }

    pub fn append_items(&self, id: &str, items: &[Item]) -> Result<()> {
        let records: Vec<Record> = items
            .iter()
            .cloned()
            .map(|item| Record::Item { item })
            .collect();
        self.append(id, &records)
    }

    pub fn load(&self, id: &str) -> Result<Option<SessionData>> {
        let path = self.path(id)?;
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(self.load_unsaved(id)),
            Err(e) => return Err(e).with_context(|| format!("opening {}", path.display())),
        };
        let updated_at = file
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut data = SessionData {
            id: id.into(),
            cwd: PathBuf::new(),
            created_at: String::new(),
            parent: None,
            agent: None,
            branch_of: None,
            title: None,
            items: vec![],
            spent: 0.0,
            goal: None,
            side_of: None,
            updated_at,
            skipped_lines: vec![],
        };
        for (n, line) in BufReader::new(file).split(b'\n').enumerate() {
            // A crash can cut a line inside a multi-byte character; that line is skipped like any broken one
            // rather than making the whole session unreadable.
            let Ok(line) = String::from_utf8(line?) else {
                tracing::warn!("{}: skipping line {}: not UTF-8", path.display(), n + 1);
                data.skipped_lines.push(n + 1);
                continue;
            };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Record>(&line) {
                Ok(Record::Meta {
                    cwd,
                    created_at,
                    parent,
                    agent,
                    branch_of,
                    ..
                }) => {
                    data.cwd = cwd;
                    data.created_at = created_at;
                    data.parent = parent;
                    data.agent = agent;
                    data.branch_of = branch_of;
                }
                Ok(Record::Item { item }) => data.items.push(item),
                Ok(Record::Title { title }) => data.title = Some(title),
                Ok(Record::Replace { items }) => data.items = items,
                Ok(Record::Spent { usd }) => data.spent = usd,
                Ok(Record::Goal { goal }) => data.goal = goal,
                Ok(Record::Side { of }) => data.side_of = of,
                // A line cut short by a crash, or a record from a newer version.
                Err(e) => {
                    tracing::warn!("{}: skipping line {}: {e}", path.display(), n + 1);
                    data.skipped_lines.push(n + 1);
                }
            }
        }
        Ok(Some(data))
    }

    /// A session started here and not written yet, as loading it would give it: no history.
    fn load_unsaved(&self, id: &str) -> Option<SessionData> {
        let Record::Meta {
            cwd,
            created_at,
            parent,
            agent,
            branch_of,
            ..
        } = self.unsaved().get(id)?.clone()
        else {
            return None;
        };
        Some(SessionData {
            id: id.into(),
            cwd,
            created_at,
            parent,
            agent,
            branch_of,
            title: None,
            items: vec![],
            spent: 0.0,
            goal: None,
            side_of: None,
            updated_at: SystemTime::now(),
            skipped_lines: vec![],
        })
    }

    /// Sessions, most recently changed first; only those started in `cwd` when given, or in a worktree Codezal made
    /// of it for a chat, which is the same project. Left out are subagent
    /// sessions, which belong to their parent's conversation, and sessions without any history, such as one only
    /// renamed before its first message. Archived ones are listed, marked.
    pub fn list(&self, cwd: Option<&Path>) -> Result<Vec<SessionSummary>> {
        let archived = archive::read(&self.dir);
        let mut out: Vec<SessionSummary> = summaries::scan(&self.dir)?
            .into_iter()
            .filter(|(_, e)| e.parent.is_none() && e.side_of.is_none() && e.has_items)
            .filter(|(_, e)| {
                cwd.is_none_or(|c| {
                    c == e.cwd
                        || Path::new(codezal_worktree::project_of(&e.cwd.to_string_lossy())) == c
                })
            })
            .map(|(id, e)| SessionSummary {
                archived: archived.contains(&id),
                updated_at: e.updated_at(),
                id,
                cwd: e.cwd,
                title: e.title,
                branch_of: e.branch_of,
            })
            .collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    /// Archives session `id`, or takes it back out. Its file is left as it is, so archiving neither moves it up
    /// the list nor is undone when compaction writes the file anew.
    pub fn set_archived(&self, id: &str, archived: bool) -> Result<()> {
        if !self.path(id)?.exists() {
            bail!("no session {id}");
        }
        let _marks = self.marks.lock().unwrap_or_else(PoisonError::into_inner);
        archive::set(&self.dir, id, archived)
    }

    /// Writes the session anew with `items` as its whole history, keeping its meta record, title and cost.
    pub fn rewrite(&self, id: &str, items: &[Item]) -> Result<()> {
        let mut unsaved = self.unsaved();
        if let Some(meta) = unsaved.get(id) {
            // Nothing to keep but the meta record; an empty history still writes nothing.
            if items.is_empty() {
                return Ok(());
            }
            let records = std::iter::once(meta.clone())
                .chain(items.iter().cloned().map(|item| Record::Item { item }));
            self.write_whole(id, records)?;
            unsaved.remove(id);
            return Ok(());
        }
        drop(unsaved);
        let path = self.path(id)?;
        let file = File::open(&path).with_context(|| format!("opening {}", path.display()))?;
        let Header {
            meta: Some(meta),
            title,
            spent,
            goal,
            side_of,
            ..
        } = header(file)
        else {
            bail!("{} has no meta record", path.display());
        };
        let records = std::iter::once(meta)
            .chain(title.map(|title| Record::Title { title }))
            .chain(spent.map(|usd| Record::Spent { usd }))
            .chain(goal.flatten().map(|g| Record::Goal { goal: Some(g) }))
            .chain(side_of.map(|of| Record::Side { of: Some(of) }))
            .chain(items.iter().cloned().map(|item| Record::Item { item }));
        self.write_whole(id, records)
    }

    /// Writes session `id`'s file with `records`, through a temporary file renamed into place.
    fn write_whole(&self, id: &str, records: impl Iterator<Item = Record>) -> Result<()> {
        let path = self.path(id)?;
        let mut buf = Vec::new();
        for r in records {
            serde_json::to_writer(&mut buf, &r)?;
            buf.push(b'\n');
        }
        write_private(&tmp_path(&self.dir, &format!("{id}.jsonl")), &path, &buf)
    }

    /// Reads only the meta and title records of one file, not its history.
    fn summary(&self, id: &str) -> Result<Option<(SessionSummary, Option<String>)>> {
        let path = self.path(id)?;
        let Ok(file) = File::open(&path) else {
            return Ok(None);
        };
        let updated_at = file
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let Header { meta, title, .. } = header(file);
        let Some(Record::Meta {
            cwd,
            parent,
            branch_of,
            ..
        }) = meta
        else {
            return Ok(None);
        };
        Ok(Some((
            SessionSummary {
                id: id.into(),
                cwd,
                title,
                updated_at,
                branch_of,
                archived: false,
            },
            parent,
        )))
    }

    /// Deletes a session with the subagent sessions it started and its side chats, which are not listed and so
    /// could not be deleted on their own.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let path = self.path(id)?;
        let unsaved = self.unsaved().remove(id).is_some();
        let deleted = match fs::remove_file(&path) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => unsaved,
            Err(e) => return Err(e.into()),
        };
        // The session is gone already: a folder that cannot be read for its subagents does not undo that.
        match summaries::scan(&self.dir) {
            Ok(all) => {
                for (child, e) in all {
                    if e.parent.as_deref() == Some(id) || e.side_of.as_deref() == Some(id) {
                        let _ = fs::remove_file(self.dir.join(format!("{child}.jsonl")));
                    }
                }
            }
            Err(e) => tracing::warn!("session {id}: cannot look for its subagents: {e:#}"),
        }
        let marks = self.marks.lock().unwrap_or_else(PoisonError::into_inner);
        let cleared = archive::set(&self.dir, id, false);
        drop(marks);
        if let Err(e) = cleared {
            tracing::warn!("session {id}: cannot clear its archive mark: {e:#}");
        }
        Ok(deleted)
    }
}

/// The meta record, the last title and the last cost of an open session file, and whether it holds any history,
/// read without parsing the history.
fn header(file: File) -> Header {
    let mut h = Header::default();
    for line in BufReader::new(file).split(b'\n') {
        let Ok(line) = line else { break };
        // Records are written with their type first. An item is parsed only until one is whole, as `load` skips one
        // cut short by a crash; any after it cannot change that there is history.
        if line.starts_with(br#"{"type":"item""#) {
            h.has_items = h.has_items || serde_json::from_slice::<Record>(&line).is_ok();
            continue;
        }
        // A broken line, as `load` skips it; the title may come after it.
        let Ok(line) = String::from_utf8(line) else {
            continue;
        };
        if !["meta", "title", "spent", "replace", "goal", "side"]
            .iter()
            .any(|t| line.contains(&format!("\"type\":\"{t}\"")))
        {
            continue;
        }
        match serde_json::from_str::<Record>(&line) {
            Ok(m @ Record::Meta { .. }) => h.meta = Some(m),
            Ok(Record::Title { title }) => h.title = Some(title),
            Ok(Record::Spent { usd }) => h.spent = Some(usd),
            Ok(Record::Goal { goal }) => h.goal = Some(goal),
            Ok(Record::Side { of }) => h.side_of = of,
            Ok(Record::Replace { items }) => h.has_items = !items.is_empty(),
            _ => {}
        }
    }
    h
}

/// Whether what `file` holds ends with a whole line, as an empty one does.
fn ends_a_line(file: &mut File) -> std::io::Result<bool> {
    if file.seek(SeekFrom::End(0))? == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(last == *b"\n")
}

/// A name in `dir` to write `name` anew under, its own for every write, so two writes at once, in this process or
/// another, never share one. A dot name ending in `.tmp` is never taken for a session.
fn tmp_path(dir: &Path, name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".{name}.{}.{n}.tmp", std::process::id()))
}

/// Writes `bytes` to `path` readable by the user alone, through `tmp` renamed into place, so a crash leaves the
/// old file or the new one whole. A `tmp` left by a failed write is removed.
fn write_private(tmp: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    let written = write_then_rename(tmp, path, bytes);
    if written.is_err() {
        let _ = fs::remove_file(tmp);
    }
    written
}

fn write_then_rename(tmp: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(tmp)
        .with_context(|| format!("opening {}", tmp.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_items_title_and_compaction() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.create("s1", Path::new("/w"), None, None).unwrap();
        store
            .append_items(
                "s1",
                &[Item::user_text("a"), Item::Assistant { text: "b".into() }],
            )
            .unwrap();
        store
            .append("s1", &[Record::Title { title: "T".into() }])
            .unwrap();
        let d = store.load("s1").unwrap().unwrap();
        assert_eq!(d.items.len(), 2);
        assert_eq!(d.title.as_deref(), Some("T"));
        assert_eq!(d.cwd, PathBuf::from("/w"));
        store
            .append(
                "s1",
                &[Record::Replace {
                    items: vec![Item::summary("s")],
                }],
            )
            .unwrap();
        store.append_items("s1", &[Item::user_text("c")]).unwrap();
        assert_eq!(store.load("s1").unwrap().unwrap().items.len(), 2);
    }

    #[test]
    fn a_branch_is_listed_with_its_origin_and_outlives_it() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.create("a", Path::new("/w"), None, None).unwrap();
        store
            .append(
                "a",
                &[
                    Record::Title { title: "T".into() },
                    Record::Spent { usd: 1.5 },
                ],
            )
            .unwrap();
        store.append_items("a", &[Item::user_text("x")]).unwrap();
        store.branch("a", "b", &[Item::user_text("x")]).unwrap();
        assert!(store.branch("a", "b", &[]).is_err(), "never over another");
        let b = store.load("b").unwrap().unwrap();
        assert_eq!(b.branch_of.as_deref(), Some("a"));
        assert_eq!((b.parent, b.title.as_deref()), (None, Some("T")));
        assert_eq!((b.items.len(), b.spent), (1, 0.0));
        assert_eq!(b.cwd, PathBuf::from("/w"));
        assert_eq!(store.branch_of("b").as_deref(), Some("a"));
        assert_eq!(store.branch_of("a"), None);
        // Rewriting a branch, as going back does, keeps what it was branched from.
        store.rewrite("b", &[Item::user_text("y")]).unwrap();
        assert_eq!(store.branch_of("b").as_deref(), Some("a"));
        let listed = store.list(None).unwrap();
        assert_eq!(listed.len(), 2);
        let b = listed.iter().find(|s| s.id == "b").unwrap();
        assert_eq!(b.branch_of.as_deref(), Some("a"));
        assert!(store.delete("a").unwrap());
        assert!(store.load("b").unwrap().is_some());
    }

    #[test]
    fn rewriting_keeps_meta_title_and_cost_and_drops_the_old_history() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.create("s3", Path::new("/w"), None, None).unwrap();
        store
            .append_items("s3", &[Item::user_text("x".repeat(10_000))])
            .unwrap();
        store
            .append(
                "s3",
                &[
                    Record::Title { title: "T".into() },
                    Record::Spent { usd: 0.25 },
                    Record::Spent { usd: 0.5 },
                ],
            )
            .unwrap();
        let before = fs::metadata(store.dir().join("s3.jsonl")).unwrap().len();
        store.rewrite("s3", &[Item::summary("s")]).unwrap();
        store.append_items("s3", &[Item::user_text("c")]).unwrap();
        let after = fs::metadata(store.dir().join("s3.jsonl")).unwrap().len();
        assert!(after < before / 10, "{before} -> {after}");
        let d = store.load("s3").unwrap().unwrap();
        assert_eq!(d.items, [Item::summary("s"), Item::user_text("c")]);
        assert_eq!(d.title.as_deref(), Some("T"));
        assert_eq!(d.spent, 0.5);
        assert_eq!(d.cwd, PathBuf::from("/w"));
        assert!(d.skipped_lines.is_empty());
        assert_eq!(store.list(None).unwrap().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.dir().join("s3.jsonl"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn tolerates_a_truncated_last_line() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.create("s2", Path::new("/w"), None, None).unwrap();
        store.append_items("s2", &[Item::user_text("a")]).unwrap();
        let mut f = OpenOptions::new()
            .append(true)
            .open(store.dir().join("s2.jsonl"))
            .unwrap();
        f.write_all(b"{\"type\":\"item\",\"item\":{\"ty").unwrap();
        let d = store.load("s2").unwrap().unwrap();
        assert_eq!(d.items.len(), 1);
        // Line 1 is the meta record, line 2 the item, line 3 the broken one.
        assert_eq!(d.skipped_lines, [3]);
    }

    #[test]
    fn a_record_written_after_a_line_cut_short_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.create("s1", Path::new("/w"), None, None).unwrap();
        store.append_items("s1", &[Item::user_text("one")]).unwrap();
        let path = store.path("s1").unwrap();
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(br#"{"type":"item","item":{"type":"user"#)
            .unwrap();
        store.append_items("s1", &[Item::user_text("two")]).unwrap();
        store
            .append_items("s1", &[Item::user_text("three")])
            .unwrap();
        let d = store.load("s1").unwrap().unwrap();
        assert_eq!(
            d.items,
            ["one", "two", "three"].map(Item::user_text).to_vec()
        );
        assert_eq!(d.skipped_lines.len(), 1);
    }

    #[test]
    fn a_line_that_is_not_utf8_is_skipped_not_fatal() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.create("s4", Path::new("/w"), None, None).unwrap();
        store.append("s4", &[Record::Spent { usd: 0.1 }]).unwrap();
        let mut f = OpenOptions::new()
            .append(true)
            .open(store.dir().join("s4.jsonl"))
            .unwrap();
        f.write_all(b"{\"type\":\"item\",\"item\":\"\xc3\n")
            .unwrap();
        drop(f);
        store
            .append("s4", &[Record::Title { title: "T".into() }])
            .unwrap();
        store.append_items("s4", &[Item::user_text("a")]).unwrap();
        let d = store.load("s4").unwrap().unwrap();
        assert_eq!(d.items, [Item::user_text("a")]);
        assert_eq!(d.title.as_deref(), Some("T"));
        assert_eq!(d.skipped_lines, [3]);
        let listed = store.list(None).unwrap();
        assert_eq!(listed[0].title.as_deref(), Some("T"));
    }

    #[test]
    fn a_side_chat_is_kept_out_of_the_list_until_it_is_made_its_own_and_goes_with_its_session() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.create("a", Path::new("/one"), None, None).unwrap();
        store.append_items("a", &[Item::user_text("x")]).unwrap();
        store
            .side("a", "s", &[Item::user_text("x")], "T (side)")
            .unwrap();
        let ids = |store: &Store| -> Vec<String> {
            store
                .list(None)
                .unwrap()
                .into_iter()
                .map(|s| s.id)
                .collect()
        };
        assert_eq!(ids(&store), ["a"]);
        assert_eq!(store.sides_of("a"), ["s"]);
        let s = store.load("s").unwrap().unwrap();
        assert_eq!(
            (s.side_of.as_deref(), s.title.as_deref()),
            (Some("a"), Some("T (side)"))
        );
        assert_eq!(s.cwd, Path::new("/one"));
        // Writing the history anew keeps it a side chat.
        store.rewrite("s", &[Item::user_text("y")]).unwrap();
        assert_eq!(
            store.load("s").unwrap().unwrap().side_of.as_deref(),
            Some("a")
        );
        // Deleting the session deletes its side chat.
        store.side("a", "t", &[Item::user_text("x")], "T").unwrap();
        store.append("t", &[Record::Side { of: None }]).unwrap();
        assert!(ids(&store).contains(&"t".to_string()));
        assert!(store.delete("a").unwrap());
        assert!(store.load("s").unwrap().is_none());
        assert!(store.load("t").unwrap().is_some(), "made its own, it stays");
    }

    #[test]
    fn a_folder_s_list_holds_its_chats_in_worktrees() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        for (id, cwd) in [("a", "/p"), ("b", "/p/.codezal/worktrees/abc"), ("c", "/q")] {
            store.create(id, Path::new(cwd), None, None).unwrap();
            store.append_items(id, &[Item::user_text("x")]).unwrap();
        }
        let mut ids: Vec<String> = store
            .list(Some(Path::new("/p")))
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn lists_by_cwd_and_rejects_bad_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        for (id, cwd) in [("a", "/one"), ("b", "/two")] {
            store.create(id, Path::new(cwd), None, None).unwrap();
            store.append_items(id, &[Item::user_text("x")]).unwrap();
        }
        assert_eq!(store.list(None).unwrap().len(), 2);
        let l = store.list(Some(Path::new("/two"))).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].id, "b");

        // A subagent's session is kept and loads with its parent, but is not listed.
        store
            .create("c", Path::new("/two"), Some("b"), Some("explore"))
            .unwrap();
        store.append_items("c", &[Item::user_text("y")]).unwrap();
        assert_eq!(store.list(None).unwrap().len(), 2);
        let c = store.load("c").unwrap().unwrap();
        assert_eq!(
            (c.parent.as_deref(), c.agent.as_deref()),
            (Some("b"), Some("explore"))
        );
        assert_eq!(store.load("b").unwrap().unwrap().parent, None);
        // Deleting the parent deletes its subagents too.
        assert!(store.delete("b").unwrap());
        assert!(store.load("c").unwrap().is_none());
        assert!(store.load("../x").is_err());
        assert!(store.delete("a").unwrap());
        assert!(store.load("a").unwrap().is_none());
    }

    fn file(store: &Store, id: &str) -> PathBuf {
        store.dir().join(format!("{id}.jsonl"))
    }

    #[test]
    fn a_session_is_written_by_its_first_record_and_not_before() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.create("s", Path::new("/w"), None, None).unwrap();
        assert!(!file(&store, "s").exists());
        assert!(store.exists("s"));
        assert!(store.create("s", Path::new("/w"), None, None).is_err());
        // Opened again before it has a record, it is there with no history.
        let d = store.load("s").unwrap().unwrap();
        assert_eq!((d.cwd, d.items.len()), (PathBuf::from("/w"), 0));
        // A rewrite to nothing, as going back to before the first message does, still writes nothing.
        store.rewrite("s", &[]).unwrap();
        assert!(!file(&store, "s").exists());

        store.append_items("s", &[Item::user_text("a")]).unwrap();
        let text = fs::read_to_string(file(&store, "s")).unwrap();
        assert!(text.starts_with(r#"{"type":"meta""#), "{text}");
        store.append_items("s", &[Item::user_text("b")]).unwrap();
        let d = store.load("s").unwrap().unwrap();
        assert_eq!(d.items.len(), 2);
        assert!(d.skipped_lines.is_empty());
        assert_eq!(
            fs::read_to_string(file(&store, "s"))
                .unwrap()
                .matches("\"type\":\"meta\"")
                .count(),
            1
        );

        // One never written is forgotten when it closes, and deleting one counts as deleting it.
        store.create("t", Path::new("/w"), None, None).unwrap();
        store.discard_unsaved("t");
        assert!(!store.exists("t"));
        // A record that comes after, from a turn the close did not stop in time, makes no file without a meta record.
        assert!(store.append_items("t", &[Item::user_text("late")]).is_err());
        assert!(!file(&store, "t").exists());
        store.create("u", Path::new("/w"), None, None).unwrap();
        assert!(store.delete("u").unwrap());
        assert!(!store.exists("u"));
    }

    #[test]
    fn a_session_without_history_is_not_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        // Renamed before its first message: written, with a title and no history.
        store.create("named", Path::new("/w"), None, None).unwrap();
        store
            .append("named", &[Record::Title { title: "T".into() }])
            .unwrap();
        // As an earlier version left a session started and left: the meta record alone.
        fs::write(
            file(&store, "old"),
            r#"{"type":"meta","id":"old","cwd":"/w","createdAt":"2026-01-01T00:00:00Z","version":1}
"#,
        )
        .unwrap();
        // Compacted by an earlier version down to nothing.
        store
            .create("emptied", Path::new("/w"), None, None)
            .unwrap();
        store
            .append_items("emptied", &[Item::user_text("a")])
            .unwrap();
        store
            .append("emptied", &[Record::Replace { items: vec![] }])
            .unwrap();
        store.create("real", Path::new("/w"), None, None).unwrap();
        store.append_items("real", &[Item::user_text("a")]).unwrap();
        // Cut short by a crash while its first message was written.
        fs::write(
            file(&store, "cut"),
            "{\"type\":\"meta\",\"id\":\"cut\",\"cwd\":\"/w\",\"createdAt\":\"2026-01-01T00:00:00Z\",\"version\":1}\n{\"type\":\"item\",\"item\":{\"ty",
        )
        .unwrap();
        let ids: Vec<String> = store
            .list(None)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, ["real"]);
        assert!(store.load("old").unwrap().is_some());
    }

    #[test]
    fn the_list_is_the_same_with_a_missing_stale_or_damaged_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        for id in ["a", "b", "c"] {
            store.create(id, Path::new("/w"), None, None).unwrap();
            store.append_items(id, &[Item::user_text(id)]).unwrap();
        }
        store
            .append(
                "b",
                &[Record::Title {
                    title: "one".into(),
                }],
            )
            .unwrap();
        let first = store.list(None).unwrap();
        let cache = store.dir().join(".summaries.json");
        assert!(cache.exists());
        assert_eq!(store.list(None).unwrap(), first);

        // A change since the cache was written is seen: a new title, a deleted session, a new one.
        store
            .append(
                "b",
                &[Record::Title {
                    title: "two".into(),
                }],
            )
            .unwrap();
        fs::remove_file(file(&store, "c")).unwrap();
        store.create("d", Path::new("/w"), None, None).unwrap();
        store.append_items("d", &[Item::user_text("d")]).unwrap();
        let after = store.list(None).unwrap();
        let titles: Vec<(&str, Option<&str>)> = after
            .iter()
            .map(|s| (s.id.as_str(), s.title.as_deref()))
            .collect();
        assert_eq!(titles.len(), 3);
        assert!(titles.contains(&("b", Some("two"))));
        assert!(!titles.iter().any(|(id, _)| *id == "c"));

        for broken in ["", "{", r#"{"version":99,"entries":{}}"#, "[1,2]"] {
            fs::write(&cache, broken).unwrap();
            assert_eq!(store.list(None).unwrap(), after, "cache {broken:?}");
        }
        fs::remove_file(&cache).unwrap();
        assert_eq!(store.list(None).unwrap(), after);
        // A file that has not changed is not read again: one that cannot be read is still listed from the cache.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let b = file(&store, "b");
            fs::set_permissions(&b, fs::Permissions::from_mode(0o000)).unwrap();
            let listed = store.list(None).unwrap();
            fs::set_permissions(&b, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(listed, after);
        }
        // A temporary file left by a write that never finished goes once it is old; a fresh one may be in use.
        let fresh = store.dir().join(".x.jsonl.1.0.tmp");
        let old = store.dir().join(".x.jsonl.1.1.tmp");
        fs::write(&fresh, "").unwrap();
        fs::write(&old, "").unwrap();
        let hour_ago = SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60);
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(hour_ago)
            .unwrap();
        store.list(None).unwrap();
        assert!(fresh.exists() && !old.exists());
        // A cache entry that says a file has history it no longer has is not believed.
        store.rewrite("a", &[]).unwrap();
        assert!(!store.list(None).unwrap().iter().any(|s| s.id == "a"));
    }

    #[test]
    fn archiving_marks_a_session_and_survives_a_rewrite_but_not_a_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        for id in ["a", "b"] {
            store.create(id, Path::new("/w"), None, None).unwrap();
            store.append_items(id, &[Item::user_text(id)]).unwrap();
        }
        let before = fs::metadata(file(&store, "a")).unwrap().modified().unwrap();
        store.set_archived("a", true).unwrap();
        // The session's own file is left as it is.
        assert_eq!(
            fs::metadata(file(&store, "a")).unwrap().modified().unwrap(),
            before
        );
        let archived = |store: &Store| -> Vec<String> {
            store
                .list(None)
                .unwrap()
                .into_iter()
                .filter(|s| s.archived)
                .map(|s| s.id)
                .collect()
        };
        assert_eq!(archived(&store), ["a"]);
        store.rewrite("a", &[Item::summary("s")]).unwrap();
        assert_eq!(archived(&store), ["a"]);
        store.set_archived("a", false).unwrap();
        assert!(archived(&store).is_empty());
        store.set_archived("b", true).unwrap();
        assert!(store.delete("b").unwrap());
        store.create("b", Path::new("/w"), None, None).unwrap();
        store.append_items("b", &[Item::user_text("b")]).unwrap();
        assert!(
            archived(&store).is_empty(),
            "a new session under an old id starts unarchived"
        );
        assert!(store.set_archived("nope", true).is_err());
        // A marks file that cannot be read is not written over: the marks in it are for the person to mend.
        let marks = store.dir().join("archived.json");
        fs::write(&marks, "[\"a\", \"b").unwrap();
        assert!(store.set_archived("a", true).is_err());
        assert_eq!(fs::read_to_string(&marks).unwrap(), "[\"a\", \"b");
        assert!(store.list(None).unwrap().iter().all(|s| !s.archived));
        fs::remove_file(&marks).unwrap();

        // Many marks set at once all stay.
        let ids: Vec<String> = (0..16).map(|i| format!("m{i}")).collect();
        for id in &ids {
            store.create(id, Path::new("/w"), None, None).unwrap();
            store.append_items(id, &[Item::user_text("m")]).unwrap();
        }
        std::thread::scope(|scope| {
            for id in &ids {
                let store = store.clone();
                scope.spawn(move || store.set_archived(id, true).unwrap());
            }
        });
        let marked = archived(&store);
        assert!(ids.iter().all(|id| marked.contains(id)), "{marked:?}");
        // One started and not written yet cannot be archived: it is not listed to be.
        store.create("c", Path::new("/w"), None, None).unwrap();
        assert!(store.set_archived("c", true).is_err());
    }
}
