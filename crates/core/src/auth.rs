//! API keys entered in a client, kept in `<home>/auth.json`:
//!
//! ```json
//! { "deepseek": { "type": "api_key", "key": "…" } }
//! ```
//!
//! Typing a key once is what people expect from an interactive program; a key only in the environment has to be
//! exported in every shell. The file is readable by its owner alone: it is created with mode 0600 and replaced
//! whole, never edited in place, so a crash leaves either the old file or the new one. Entries of other types are
//! kept as they are.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

pub fn path(home: &Path) -> PathBuf {
    home.join("auth.json")
}

/// The saved keys by provider id. An unreadable file counts as empty, with a warning: a broken key file should
/// not stop codezal, which still has the environment's keys.
pub fn load(home: &Path) -> BTreeMap<String, String> {
    read(home)
        .into_iter()
        .filter_map(|(id, v)| {
            if v.get("type")?.as_str()? != "api_key" {
                return None;
            }
            let key = v.get("key")?.as_str()?.trim();
            (!key.is_empty()).then(|| (id, key.to_string()))
        })
        .collect()
}

pub fn save(home: &Path, id: &str, key: &str) -> std::io::Result<()> {
    let mut all = read(home);
    all.insert(id.into(), json!({"type": "api_key", "key": key}));
    write(home, &all)
}

/// Removes a saved key; false when there was none.
pub fn remove(home: &Path, id: &str) -> std::io::Result<bool> {
    let mut all = read(home);
    if all.remove(id).is_none() {
        return Ok(false);
    }
    write(home, &all)?;
    Ok(true)
}

fn read(home: &Path) -> Map<String, Value> {
    let path = path(home);
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => m,
            // The parser's message could quote the file, keys included, so it is not shown.
            _ => {
                tracing::warn!(
                    "{} is not a JSON object; its keys are not used",
                    path.display()
                );
                Map::new()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(e) => {
            tracing::warn!("cannot read {}: {e}", path.display());
            Map::new()
        }
    }
}

fn write(home: &Path, all: &Map<String, Value>) -> std::io::Result<()> {
    if !home.exists() {
        create_private_dir(home)?;
    }
    let text = serde_json::to_string_pretty(all).map_err(std::io::Error::other)?;
    let tmp = home.join(format!(".auth.json.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        let mut f = private_file(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        std::fs::rename(&tmp, path(home))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(unix)]
fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_saved_for_the_owner_alone_and_other_entries_kept() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(
            path(&home),
            r#"{"other": {"type": "oauth", "refresh": "r"}, "old": {"type": "api_key", "key": " k0 "}}"#,
        )
        .unwrap();
        save(&home, "deepseek", "k1").unwrap();
        let keys = load(&home);
        assert_eq!(keys.get("deepseek").map(String::as_str), Some("k1"));
        assert_eq!(keys.get("old").map(String::as_str), Some("k0"));
        assert!(!keys.contains_key("other"));
        let text = std::fs::read_to_string(path(&home)).unwrap();
        assert!(text.contains("\"refresh\""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(&home)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(remove(&home, "deepseek").unwrap());
        assert!(!remove(&home, "deepseek").unwrap());
        assert!(!load(&home).contains_key("deepseek"));
    }

    #[test]
    fn a_missing_home_is_made_private_and_a_broken_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("new");
        save(&home, "p", "k").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&home).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        std::fs::write(path(&home), "not json").unwrap();
        assert!(load(&home).is_empty());
    }
}
