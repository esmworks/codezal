//! `~/.codezal/providers.json`: providers added from a client (`/providers` › Other), in the format of the config
//! file's `providers`. Their keys go to `auth.json` like any other typed key; this file holds only where they are.
//!
//! They are kept apart from `config.json`, which is the person's own: rewriting it would lose its layout. A provider
//! of the same id in `config.json` wins over one here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use codezal_providers::{ApiType, ProviderConfig};
use serde_json::{json, Map, Value};

use crate::config::ProviderEntry;

pub const FILE: &str = "providers.json";

pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The providers of the file by id; empty when there is none.
pub fn read(home: &Path) -> Result<BTreeMap<String, Value>> {
    let path = path(home);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let v: Value =
        serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
    match v.get("providers") {
        None => Ok(BTreeMap::new()),
        Some(Value::Object(m)) => Ok(m.clone().into_iter().collect()),
        Some(_) => bail!("{}: `providers` is not an object", path.display()),
    }
}

/// Keeps provider `id`, at `base_url` with the API `api_type`, under `name`.
pub fn add(home: &Path, id: &str, name: &str, api_type: &str, base_url: &str) -> Result<()> {
    std::fs::create_dir_all(home)?;
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut all = read(home)?;
    all.insert(
        id.to_string(),
        json!({ "name": name, "apiType": api_type, "baseUrl": base_url }),
    );
    let all: Map<String, Value> = all.into_iter().collect();
    let text = serde_json::to_string_pretty(&json!({ "providers": all }))?;
    crate::auth::write_private(home, FILE, &text)
        .with_context(|| format!("writing {}", path(home).display()))
}

/// Leaves provider `id` out from now on; whether it was there.
pub fn remove(home: &Path, id: &str) -> Result<bool> {
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut all = read(home)?;
    if all.remove(id).is_none() {
        return Ok(false);
    }
    let all: Map<String, Value> = all.into_iter().collect();
    let text = serde_json::to_string_pretty(&json!({ "providers": all }))?;
    crate::auth::write_private(home, FILE, &text)
        .with_context(|| format!("writing {}", path(home).display()))?;
    Ok(true)
}

/// Provider `id` as a client adds it, at `base_url` with `api`, called with `key` if it needs one: like one of the
/// config file's `providers`.
pub(crate) fn entry(
    id: &str,
    name: &str,
    api: ApiType,
    base_url: &str,
    key: Option<&str>,
) -> ProviderEntry {
    let base_url = base_url.trim_end_matches('/').to_string();
    let keyless = ProviderConfig {
        id: id.to_string(),
        api,
        base_url: base_url.clone(),
        headers: Default::default(),
        spares: Vec::new(),
    };
    ProviderEntry {
        id: id.to_string(),
        name: name.to_string(),
        api,
        saved: key.map(|k| ProviderConfig::with_key(id, api, &base_url, k)),
        env: Some(keyless),
        base_url,
        api_key_env: None,
        api_key_command: None,
        models: Vec::new(),
        configured: true,
        added: true,
    }
}

/// An id for a provider named `name`: its letters and digits in lower case, joined by `-`, and numbered when one
/// of `taken` has it already.
pub fn new_id(name: &str, taken: &[String]) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let base = if words.is_empty() {
        "custom".to_string()
    } else {
        words.join("-")
    };
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_are_kept_by_id_beside_the_config_file() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        assert!(read(home).unwrap().is_empty());
        add(home, "lab", "Lab", "openai", "http://localhost:8080/v1").unwrap();
        add(home, "gw", "Gateway", "anthropic", "https://gw.example.com").unwrap();
        let all = read(home).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all["lab"]["baseUrl"], "http://localhost:8080/v1");
        assert_eq!(all["gw"]["apiType"], "anthropic");
        assert!(!home.join("config.json").exists());
        assert!(remove(home, "lab").unwrap());
        assert!(!remove(home, "lab").unwrap());
        assert_eq!(read(home).unwrap().keys().collect::<Vec<_>>(), ["gw"]);
    }

    #[test]
    fn an_id_is_made_from_the_name_and_numbered_when_taken() {
        assert_eq!(new_id("My Lab (GPU)", &[]), "my-lab-gpu");
        assert_eq!(new_id("…", &[]), "custom");
        let taken = vec!["openai".to_string(), "openai-2".to_string()];
        assert_eq!(new_id("OpenAI", &taken), "openai-3");
    }
}
