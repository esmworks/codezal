//! Which sessions are archived: kept, and out of the usual list until taken back out. The marks live in a file of
//! their own, not in the sessions' files: a record written into a session would make it the most recently changed
//! one, and compaction writes a session's file anew with its history alone.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::{tmp_path, write_private};

/// Not a `.jsonl` name, so it is never taken for a session.
const FILE: &str = "archived.json";

/// The archived sessions' ids for the list; none when there is no file. One that cannot be read is logged and
/// listed as none, so a damaged file costs the marks in the list, not the list.
pub(crate) fn read(dir: &Path) -> BTreeSet<String> {
    read_strict(dir).unwrap_or_else(|e| {
        tracing::warn!("{e:#}");
        BTreeSet::new()
    })
}

/// The archived sessions' ids; none when there is no file, an error when there is one that cannot be read.
fn read_strict(dir: &Path) -> Result<BTreeSet<String>> {
    let path = dir.join(FILE);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    serde_json::from_slice(&bytes).with_context(|| format!("reading {}", path.display()))
}

/// Marks session `id` archived, or takes the mark off. The caller holds the store's lock on the marks. A marks file
/// that cannot be read is left for the person to mend, not written over with the one mark changed here.
pub(crate) fn set(dir: &Path, id: &str, archived: bool) -> Result<()> {
    let mut ids = read_strict(dir)?;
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
