//! Which sessions are archived: kept, and out of the usual list until taken back out. The marks live in a file of
//! their own, not in the sessions' files: a record written into a session would make it the most recently changed
//! one, and compaction writes a session's file anew with its history alone.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::Result;

use crate::{tmp_path, write_private};

/// Not a `.jsonl` name, so it is never taken for a session.
const FILE: &str = "archived.json";

/// The archived sessions' ids; none when there is no file. A file that cannot be read is logged and taken for
/// none, so a damaged one costs the marks, not the list.
pub(crate) fn read(dir: &Path) -> BTreeSet<String> {
    let path = dir.join(FILE);
    let Ok(bytes) = fs::read(&path) else {
        return BTreeSet::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        tracing::warn!("{}: cannot read it: {e}", path.display());
        BTreeSet::new()
    })
}

/// Marks session `id` archived, or takes the mark off. The caller holds the store's lock on the marks.
pub(crate) fn set(dir: &Path, id: &str, archived: bool) -> Result<()> {
    let mut ids = read(dir);
    let changed = if archived {
        ids.insert(id.to_string())
    } else {
        ids.remove(id)
    };
    if !changed {
        return Ok(());
    }
    write_private(
        &tmp_path(dir, FILE),
        &dir.join(FILE),
        &serde_json::to_vec(&ids)?,
    )
}
