//! `~/.codezal/mcp.json`: the MCP servers added with `codezal mcp add`, in the format of `mcpServers`.
//!
//! They are kept apart from `config.json`, which is the person's own: rewriting it would lose its layout and could
//! change which provider comes first, and that one is the default. Servers of both files join every session; a
//! name in `config.json` wins over the same name here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use codezal_protocol::McpServer;
use serde_json::{json, Map, Value};

pub const FILE: &str = "mcp.json";

pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The servers of the file by name; empty when there is none.
pub fn read(home: &Path) -> Result<BTreeMap<String, Value>> {
    let path = path(home);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let v: Value =
        serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
    match v.get("mcpServers") {
        None => Ok(BTreeMap::new()),
        Some(Value::Object(m)) => Ok(m.clone().into_iter().collect()),
        Some(_) => bail!("{}: `mcpServers` is not an object", path.display()),
    }
}

fn write(home: &Path, servers: &BTreeMap<String, Value>) -> Result<()> {
    let all: Map<String, Value> = servers.clone().into_iter().collect();
    let text = serde_json::to_string_pretty(&json!({ "mcpServers": all }))?;
    // Owner-only: an `env` or a header added here may be a token.
    crate::auth::write_private(home, FILE, &text)
        .with_context(|| format!("writing {}", path(home).display()))
}

/// The names `config.json` gives servers, read as written: a name there wins over one here.
fn config_names(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| {
            v.get("mcpServers")?
                .as_object()
                .map(|m| m.keys().cloned().collect())
        })
        .unwrap_or_default()
}

/// Adds the server `entry` as `name`. A name already here is replaced only when `replace`; one in `config.json`
/// is left to be changed there, since it would win anyway. The entry is checked as a session would read it first,
/// with `${VAR}` taken as set: the variable may be set only where codezal runs.
pub fn add(home: &Path, name: &str, entry: Value, replace: bool) -> Result<()> {
    if name.trim().is_empty() || name.chars().any(char::is_whitespace) {
        bail!("a server's name is one word");
    }
    if config_names(home).iter().any(|n| n == name) {
        bail!(
            "`{name}` is in {}; change it there",
            home.join("config.json").display()
        );
    }
    crate::config::mcp_server(name, &entry, &|_| Some("x".into()))
        .map_err(|why| anyhow::anyhow!("`{name}` cannot be used: {why}"))?;
    std::fs::create_dir_all(home)?;
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut servers = read(home)?;
    if servers.contains_key(name) && !replace {
        bail!("`{name}` is there already; add --force to replace it");
    }
    servers.insert(name.to_string(), entry);
    write(home, &servers)
}

/// Removes `name`; false when it is not here.
pub fn remove(home: &Path, name: &str) -> Result<bool> {
    if !path(home).exists() {
        return Ok(false);
    }
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut servers = read(home)?;
    if servers.remove(name).is_none() {
        return Ok(false);
    }
    write(home, &servers)?;
    Ok(true)
}

/// A server as `codezal mcp list` shows it: never a value of its `env` or `headers`, which may be tokens.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub name: String,
    /// Where it is named.
    pub from: String,
    /// The command and its arguments, or the URL.
    pub what: String,
    /// Off, not allowed yet, written wrong, or replaced by another of the same name; `None` when it is used.
    pub not_used: Option<String>,
    /// The names of its variables and headers.
    pub secrets: Vec<String>,
}

/// Every server a session in `cwd` could use, from `config.json`, this file and the project's `.mcp.json`, in that
/// order.
pub fn list(home: &Path, cwd: &Path) -> Vec<Listed> {
    let config: BTreeMap<String, Value> = std::fs::read_to_string(home.join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("mcpServers").cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let own = read(home);
    let project = crate::project_mcp::listing(cwd, home);
    let mut out: Vec<Listed> = config
        .iter()
        .map(|(name, v)| describe(name, v, "config.json"))
        .collect();
    match &own {
        Ok(own) => out.extend(own.iter().map(|(name, v)| {
            let mut l = describe(name, v, FILE);
            if config.contains_key(name) {
                l.not_used = Some("config.json has a server of this name".into());
            }
            l
        })),
        Err(e) => out.push(Listed {
            name: "?".into(),
            from: FILE.into(),
            what: String::new(),
            not_used: Some(format!("{e:#}")),
            secrets: vec![],
        }),
    }
    if let Some((file, servers, allowed)) = project {
        let held = match allowed {
            Some(true) => None,
            Some(false) => Some("refused"),
            None => Some("not allowed yet: open codezal here to answer"),
        };
        let used: Vec<String> = servers
            .iter()
            .filter(|_| held.is_none())
            .filter(|(name, v)| describe(name, v, "").not_used.is_none())
            .map(|(name, _)| name.clone())
            .collect();
        // The project's own server takes the place of one of the same name elsewhere.
        for l in &mut out {
            if l.not_used.is_none() && used.contains(&l.name) {
                l.not_used = Some("the project's .mcp.json replaces it".into());
            }
        }
        out.extend(servers.iter().map(|(name, v)| {
            let mut l = describe(name, v, &file.display().to_string());
            if l.not_used.is_none() {
                l.not_used = held.map(str::to_string);
            }
            l
        }));
    }
    out
}

fn describe(name: &str, v: &Value, from: &str) -> Listed {
    let words = |key: &str| -> Vec<String> {
        v.get(key)
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    };
    let mut secrets = words("env");
    secrets.extend(words("headers"));
    let (what, not_used) = match crate::config::mcp_server(name, v, &|_| Some("x".into())) {
        Ok(Some(c)) => (
            match &c.server {
                McpServer::Stdio { command, args, .. } => std::iter::once(command.as_str())
                    .chain(args.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" "),
                McpServer::Http { url, .. } => url.clone(),
            },
            None,
        ),
        Ok(None) => (
            v.get("command")
                .or_else(|| v.get("url"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            Some("off".to_string()),
        ),
        Err(why) => (String::new(), Some(format!("written wrong: {why}"))),
    };
    Listed {
        name: name.into(),
        from: from.into(),
        what,
        not_used,
        secrets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_added_listed_and_removed_without_their_secrets() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let cwd = tempfile::tempdir().unwrap();
        std::fs::write(
            home.join("config.json"),
            r#"{"mcpServers":{"docs":{"url":"https://d/mcp"},"gh":{"command":"old"}}}"#,
        )
        .unwrap();
        add(
            home,
            "kb",
            json!({"command": "kb-mcp", "args": ["--ro"], "env": {"KB_TOKEN": "secret-1"}}),
            false,
        )
        .unwrap();
        assert!(add(home, "kb", json!({"command": "x"}), false)
            .unwrap_err()
            .to_string()
            .contains("--force"));
        assert!(add(home, "docs", json!({"command": "x"}), false)
            .unwrap_err()
            .to_string()
            .contains("change it there"));
        assert!(add(home, "bad", json!({"command": "x", "url": "u"}), false).is_err());
        assert!(add(home, "two words", json!({"command": "x"}), false).is_err());

        let listed = list(home, cwd.path());
        let kb = listed.iter().find(|l| l.name == "kb").unwrap();
        assert_eq!(kb.what, "kb-mcp --ro");
        assert_eq!(kb.secrets, ["KB_TOKEN"]);
        assert_eq!(kb.not_used, None);
        assert!(!format!("{listed:?}").contains("secret-1"));
        assert_eq!(listed.len(), 3);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(home)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(remove(home, "kb").unwrap());
        assert!(!remove(home, "kb").unwrap());
        assert!(read(home).unwrap().is_empty());
    }
}
