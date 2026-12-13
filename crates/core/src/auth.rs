//! API keys entered in a client, kept in `<home>/auth.json`:
//!
//! ```json
//! { "deepseek": { "type": "api_key", "key": "…", "spares": ["…"] } }
//! ```
//!
//! `spares` are more keys of the same provider, tried in turn when the ones before them reach their limit; a build
//! that knows only `key` still reads the file.
//!
//! Typing a key once is what people expect from an interactive program; a key only in the environment has to be
//! exported in every shell. The file is readable by its owner alone: it is created with mode 0600 and replaced
//! whole, never edited in place, so a crash leaves either the old file or the new one. Entries of other types are
//! kept as they are, and a file that cannot be read is never written over: it may hold keys only it has.
//! Changes take turns, within one process and across processes (a lock on a file beside it), so two logins at
//! once, in one codezal or in two, both end up in the file.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde_json::{json, Map, Value};

/// Held while auth.json is read, changed and written back.
static WRITING: Mutex<()> = Mutex::new(());

/// A change's turn: this process's lock, then the one on `.<file>.lock` that other processes take. The file
/// lock is let go when the file is closed, so a codezal that dies holding it does not keep others waiting.
pub(crate) struct Turn {
    _process: std::sync::MutexGuard<'static, ()>,
    _file: std::fs::File,
}

fn turn(home: &Path) -> std::io::Result<Turn> {
    Turn::take(home, "auth.json")
}

impl Turn {
    /// The turn to change `file` in `home`, which other codezal processes may be changing too.
    pub(crate) fn take(home: &Path, file: &str) -> std::io::Result<Turn> {
        take_turn(home, file)
    }
}

fn take_turn(home: &Path, name: &str) -> std::io::Result<Turn> {
    let process = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    if !home.exists() {
        create_private_dir(home)?;
    }
    let path = home.join(format!(".{name}.lock"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| {
            std::io::Error::new(e.kind(), format!("cannot open {}: {e}", path.display()))
        })?;
    file.lock().map_err(|e| {
        std::io::Error::new(e.kind(), format!("cannot lock {}: {e}", path.display()))
    })?;
    Ok(Turn {
        _process: process,
        _file: file,
    })
}

const FILE: &str = "auth.json";

pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The saved keys by provider id. An unreadable file counts as empty, with a warning: a broken key file should
/// not stop codezal, which still has the environment's keys.
pub fn load(home: &Path) -> BTreeMap<String, String> {
    load_keys(home)
        .into_iter()
        .filter_map(|(id, keys)| Some((id, keys.into_iter().next()?)))
        .collect()
}

/// Each provider's saved keys, its first key first and then its spares.
pub fn load_keys(home: &Path) -> BTreeMap<String, Vec<String>> {
    let all = read(home).unwrap_or_else(|e| {
        tracing::warn!("{e}; its keys are not used");
        Map::new()
    });
    all.iter()
        .filter_map(|(id, v)| {
            let keys = keys_of(v);
            (!keys.is_empty()).then(|| (id.clone(), keys))
        })
        .collect()
}

/// The keys of one entry: its `key`, then its `spares`, without blanks or repeats.
fn keys_of(v: &Value) -> Vec<String> {
    if v.get("type").and_then(Value::as_str) != Some("api_key") {
        return Vec::new();
    }
    let first = v.get("key").and_then(Value::as_str);
    let spares = v
        .get("spares")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let mut keys: Vec<String> = Vec::new();
    for k in first.into_iter().chain(spares).map(str::trim) {
        if !k.is_empty() && !keys.iter().any(|have| have == k) {
            keys.push(k.to_string());
        }
    }
    // Spares without a first key are not used: the entry is broken, and a key nobody chose first is not guessed.
    if first.is_none_or(|f| f.trim().is_empty()) {
        return Vec::new();
    }
    keys
}

fn entry(keys: &[String]) -> Value {
    match keys {
        [] => Value::Null,
        [only] => json!({"type": "api_key", "key": only}),
        [first, spares @ ..] => json!({"type": "api_key", "key": first, "spares": spares}),
    }
}

/// Saves `key` as provider `id`'s first key; its spares stay.
pub fn save(home: &Path, id: &str, key: &str) -> std::io::Result<()> {
    let _turn = turn(home)?;
    let mut all = read(home)?;
    let old = all.get(id).map(keys_of).unwrap_or_default();
    let keys: Vec<String> = std::iter::once(key.to_string())
        .chain(old.into_iter().skip(1).filter(|k| k != key))
        .collect();
    all.insert(id.into(), entry(&keys));
    write(home, &all)
}

/// Adds `key` to provider `id`'s keys, last; the first key when it has none. False when it was there already.
pub fn add_spare(home: &Path, id: &str, key: &str) -> std::io::Result<bool> {
    let _turn = turn(home)?;
    let mut all = read(home)?;
    let mut keys = all.get(id).map(keys_of).unwrap_or_default();
    if keys.iter().any(|k| k == key) {
        return Ok(false);
    }
    keys.push(key.to_string());
    all.insert(id.into(), entry(&keys));
    write(home, &all)?;
    Ok(true)
}

/// Removes provider `id`'s spare number `index` (from 0, after its first key). False when there was none.
pub fn remove_spare(home: &Path, id: &str, index: usize) -> std::io::Result<bool> {
    let _turn = turn(home)?;
    let mut all = read(home)?;
    let mut keys = all.get(id).map(keys_of).unwrap_or_default();
    if index + 1 >= keys.len() {
        return Ok(false);
    }
    keys.remove(index + 1);
    all.insert(id.into(), entry(&keys));
    write(home, &all)?;
    Ok(true)
}

/// Removes a saved key; false when there was none.
pub fn remove(home: &Path, id: &str) -> std::io::Result<bool> {
    let _turn = turn(home)?;
    let mut all = read(home)?;
    if all.remove(id).is_none() {
        return Ok(false);
    }
    write(home, &all)?;
    Ok(true)
}

/// The whole file; empty when there is none, an error when it cannot be read or is not a JSON object.
fn read(home: &Path) -> std::io::Result<Map<String, Value>> {
    let path = path(home);
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => Ok(m),
            // The parser's message could quote the file, keys included, so it is not shown.
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} is not a JSON object; fix or remove it", path.display()),
            )),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(std::io::Error::new(
            e.kind(),
            format!("cannot read {}: {e}", path.display()),
        )),
    }
}

fn write(home: &Path, all: &Map<String, Value>) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(all).map_err(std::io::Error::other)?;
    write_private(home, FILE, &text)
}

/// Writes `text` to `name` in `home`, readable by its owner alone, whole or not at all.
pub(crate) fn write_private(home: &Path, name: &str, text: &str) -> std::io::Result<()> {
    if !home.exists() {
        create_private_dir(home)?;
    }
    // A name of its own for every write, so that no write removes or renames another's file.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = home.join(format!(".{name}.{}.{n}.tmp", std::process::id()));
    let result = (|| {
        let mut f = private_file(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        std::fs::rename(&tmp, home.join(name))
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
    fn spares_are_kept_beside_the_first_key_and_old_entries_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::write(
            path(home),
            r#"{"old": {"type": "api_key", "key": "k1"}, "lost": {"type": "api_key", "spares": ["s"]}}"#,
        )
        .unwrap();
        assert_eq!(load_keys(home)["old"], ["k1"]);
        assert!(!load_keys(home).contains_key("lost"));
        assert!(add_spare(home, "old", "k2").unwrap());
        assert!(!add_spare(home, "old", "k1").unwrap());
        assert!(add_spare(home, "new", "n1").unwrap());
        save(home, "old", "k3").unwrap();
        assert_eq!(load_keys(home)["old"], ["k3", "k2"]);
        assert_eq!(load(home)["old"], "k3");
        assert_eq!(load_keys(home)["new"], ["n1"]);
        assert!(!remove_spare(home, "old", 1).unwrap());
        assert!(remove_spare(home, "old", 0).unwrap());
        let text = std::fs::read_to_string(path(home)).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["old"], json!({"type": "api_key", "key": "k3"}));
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
        // Nor is it written over: it may hold keys only it has.
        assert!(save(&home, "q", "k2").is_err());
        assert!(remove(&home, "p").is_err());
        assert_eq!(std::fs::read_to_string(path(&home)).unwrap(), "not json");
    }

    #[test]
    fn logins_at_the_same_time_all_end_up_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let threads: Vec<_> = (0..16)
            .map(|i| {
                let home = home.clone();
                std::thread::spawn(move || save(&home, &format!("p{i}"), "k").unwrap())
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(load(&home).len(), 16);
    }

    #[test]
    fn a_login_waits_for_another_process_that_is_changing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        // Another process's turn: a handle of its own on the lock file, which this process's lock does not see.
        let other = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(home.join(".auth.json.lock"))
            .unwrap();
        other.lock().unwrap();
        let login = {
            let home = home.clone();
            std::thread::spawn(move || save(&home, "p", "k").unwrap())
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!path(&home).exists(), "the login did not wait");
        other.unlock().unwrap();
        login.join().unwrap();
        assert_eq!(load(&home).get("p").map(String::as_str), Some("k"));
    }
}
