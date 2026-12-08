//! What the session list shows of each session file, kept in a cache beside them so that listing hundreds of
//! sessions reads only the files that changed since the last list. A session's title and cost can be anywhere in
//! its file, so reading one costs the whole file. Each cached entry is used only while its file has the size and
//! change time it had when it was read, so a cache that is missing, stale, damaged or written over by another
//! process costs a read of the files, never a wrong list.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{header, tmp_path, valid_id, write_private, Header, Record};

/// Not a `.jsonl` name, so it is never taken for a session.
const FILE: &str = ".summaries.json";
/// Raised when an entry's fields change meaning; a cache of another version is read as none.
const VERSION: u32 = 3;
/// A temporary file older than this was left by a write that never finished, and is removed.
const STALE_TMP: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Entry {
    len: u64,
    modified_ns: u64,
    /// The file's inode, 0 where there is none: a file written anew is a new one, which a change time kept to the
    /// second or two on some file systems may not show.
    ino: u64,
    pub cwd: PathBuf,
    pub title: Option<String>,
    /// The session that started this one as a subagent.
    pub parent: Option<String>,
    pub branch_of: Option<String>,
    /// The session this one is a side chat of.
    #[serde(default)]
    pub side_of: Option<String>,
    /// The file holds some history.
    pub has_items: bool,
}

impl Entry {
    pub fn updated_at(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_nanos(self.modified_ns)
    }
}

#[derive(Deserialize)]
struct Cache {
    version: u32,
    entries: BTreeMap<String, Entry>,
}

#[derive(Serialize)]
struct CacheOut<'a> {
    version: u32,
    entries: &'a BTreeMap<String, Entry>,
}

/// Every session file in `dir` with what the list needs of it, from the cache where the file has not changed. The
/// cache is written again when anything in it changed.
pub(crate) fn scan(dir: &Path) -> Result<Vec<(String, Entry)>> {
    let old = read(dir);
    let mut fresh = BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Gone since the folder was read.
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if name.starts_with('.') && name.ends_with(".tmp") {
            let stale = meta
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > STALE_TMP);
            if stale {
                let _ = fs::remove_file(entry.path());
            }
            continue;
        }
        let Some(id) = name.strip_suffix(".jsonl").filter(|id| valid_id(id)) else {
            continue;
        };
        let (len, modified_ns, ino) = (meta.len(), nanos(meta.modified().ok()), inode(&meta));
        let cached = old
            .get(id)
            .filter(|e| e.len == len && e.modified_ns == modified_ns && e.ino == ino);
        // The size and time are taken before the file is read, so a file written meanwhile is read again next time.
        let Some(e) = cached
            .cloned()
            .or_else(|| read_entry(&entry.path(), len, modified_ns, ino))
        else {
            continue;
        };
        fresh.insert(id.to_string(), e);
    }
    if fresh != old {
        write(dir, &fresh);
    }
    Ok(fresh.into_iter().collect())
}

/// Reads what the list needs of one session file; none for a file without a meta record, such as one cut short
/// by a crash while it was first written.
fn read_entry(path: &Path, len: u64, modified_ns: u64, ino: u64) -> Option<Entry> {
    let Header {
        meta:
            Some(Record::Meta {
                cwd,
                parent,
                branch_of,
                ..
            }),
        title,
        has_items,
        side_of,
        ..
    } = header(File::open(path).ok()?)
    else {
        return None;
    };
    Some(Entry {
        len,
        modified_ns,
        ino,
        cwd,
        title,
        parent,
        branch_of,
        side_of,
        has_items,
    })
}

#[cfg(unix)]
fn inode(meta: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(meta)
}

#[cfg(not(unix))]
fn inode(_: &fs::Metadata) -> u64 {
    0
}

fn nanos(t: Option<SystemTime>) -> u64 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// The cached entries; none when there is no cache or it cannot be read.
fn read(dir: &Path) -> BTreeMap<String, Entry> {
    fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Cache>(&b).ok())
        .filter(|c| c.version == VERSION)
        .map(|c| c.entries)
        .unwrap_or_default()
}

/// A cache that cannot be written is only a slower next list, so a failure is logged and nothing more.
fn write(dir: &Path, entries: &BTreeMap<String, Entry>) {
    let cache = CacheOut {
        version: VERSION,
        entries,
    };
    let tmp = tmp_path(dir, FILE);
    let written = serde_json::to_vec(&cache)
        .map_err(anyhow::Error::from)
        .and_then(|b| write_private(&tmp, &dir.join(FILE), &b));
    if let Err(e) = written {
        tracing::warn!("cannot write the session list cache: {e:#}");
    }
}
