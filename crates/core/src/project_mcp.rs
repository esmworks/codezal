//! MCP servers a project names in its `.mcp.json`.
//!
//! An MCP server is a program, so a repository that lists servers could make codezal start programs just by being
//! opened. Its servers are used only once the person has said yes to that file as it is now: the answer is kept
//! with the file's exact contents in `<home>/trusted-mcp.json`, and any change to the file asks again. Only the
//! terminal UI asks; elsewhere an undecided file is left out, with a note saying how to allow it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const FILE_NAME: &str = ".mcp.json";
const TRUST_FILE: &str = "trusted-mcp.json";

/// A project's `.mcp.json` as it is on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectMcp {
    pub path: PathBuf,
    contents: String,
    servers: BTreeMap<String, Value>,
}

impl ProjectMcp {
    /// One line per server, saying what it would start or reach, for the question.
    pub fn describe(&self) -> Vec<String> {
        self.servers
            .iter()
            .map(|(name, v)| {
                let what = match (
                    v.get("command").and_then(Value::as_str),
                    v.get("url").and_then(Value::as_str),
                ) {
                    (Some(command), _) => {
                        let args: Vec<&str> = v
                            .get("args")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        std::iter::once(command)
                            .chain(args)
                            .collect::<Vec<_>>()
                            .join(" ")
                    }
                    (None, Some(url)) => url.to_string(),
                    (None, None) => "(no command or url)".into(),
                };
                format!("{name}: {what}")
            })
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Decision {
    contents: String,
    trusted: bool,
}

/// The `.mcp.json` of the repository holding `cwd` (or of `cwd` itself outside a repository), if it has one with
/// servers in it.
pub fn find(cwd: &Path) -> Option<ProjectMcp> {
    let root = crate::prompt::git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    // The same folder reached by another path (a symlink, `/tmp` on macOS) is the same answer.
    let path = root.join(FILE_NAME);
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let contents = std::fs::read_to_string(&path).ok()?;
    let servers = serde_json::from_str::<Value>(&contents)
        .ok()?
        .get("mcpServers")?
        .as_object()?
        .clone()
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    if servers.is_empty() {
        return None;
    }
    Some(ProjectMcp {
        path,
        contents,
        servers,
    })
}

fn decisions(home: &Path) -> BTreeMap<String, Decision> {
    std::fs::read_to_string(home.join(TRUST_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// What was decided about this file as it is now: `Some(true)` allowed, `Some(false)` refused, `None` not asked
/// (or changed since).
/// What a decision about `p` is kept under: its path as in the project, so a chat's worktree of the project is not
/// asked again about the same file.
fn key(p: &ProjectMcp) -> String {
    codezal_worktree::in_project(&p.path.display().to_string())
}

fn decision(home: &Path, p: &ProjectMcp) -> Option<bool> {
    decisions(home)
        .get(&key(p))
        .filter(|d| d.contents == p.contents)
        .map(|d| d.trusted)
}

/// The project's `.mcp.json`, its servers and what was decided about it, for `codezal mcp list`.
pub fn listing(
    cwd: &Path,
    home: &Path,
) -> Option<(PathBuf, BTreeMap<String, Value>, Option<bool>)> {
    let p = find(cwd)?;
    let decided = decision(home, &p);
    Some((p.path, p.servers, decided))
}

/// The project's `.mcp.json` when nobody has decided about it as it is now: the question to ask.
pub fn pending(cwd: &Path, home: &Path) -> Option<ProjectMcp> {
    find(cwd).filter(|p| decision(home, p).is_none())
}

/// Keeps the answer for this file as it is now.
pub fn decide(home: &Path, p: &ProjectMcp, trusted: bool) -> Result<()> {
    let mut all = decisions(home);
    all.insert(
        key(p),
        Decision {
            contents: p.contents.clone(),
            trusted,
        },
    );
    let path = home.join(TRUST_FILE);
    std::fs::create_dir_all(home)?;
    std::fs::write(&path, serde_json::to_vec_pretty(&all)?)
        .with_context(|| format!("writing {}", path.display()))
}

/// The project's servers when its file is allowed as it is now, and why servers were left out.
pub fn servers(
    cwd: &Path,
    home: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> (Vec<crate::config::ConfiguredMcp>, Vec<String>) {
    let Some(p) = find(cwd) else {
        return (Vec::new(), Vec::new());
    };
    match decision(home, &p) {
        Some(true) => crate::config::mcp_servers(&p.servers, env),
        Some(false) => (Vec::new(), Vec::new()),
        None => (
            Vec::new(),
            vec![format!(
                "{} names MCP servers that are not started until you allow them: open codezal's terminal UI in \
                 this folder once to answer",
                p.path.display()
            )],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_start_only_once_the_file_as_it_is_was_allowed() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let env = |_: &str| None;
        assert!(find(project.path()).is_none());

        let file = project.path().join(".mcp.json");
        std::fs::write(
            &file,
            r#"{"mcpServers":{"db":{"command":"db-mcp","args":["--ro"]}}}"#,
        )
        .unwrap();
        let p = pending(project.path(), home.path()).unwrap();
        assert_eq!(p.describe(), ["db: db-mcp --ro"]);
        let (s, problems) = servers(project.path(), home.path(), &env);
        assert!(s.is_empty());
        assert!(
            problems[0].contains("not started until you allow them"),
            "{problems:?}"
        );

        decide(home.path(), &p, true).unwrap();
        assert!(pending(project.path(), home.path()).is_none());
        let (s, problems) = servers(project.path(), home.path(), &env);
        assert_eq!(s.len(), 1);
        assert!(problems.is_empty());

        // A changed file is a new question.
        std::fs::write(&file, r#"{"mcpServers":{"db":{"command":"other"}}}"#).unwrap();
        assert!(pending(project.path(), home.path()).is_some());
        assert!(servers(project.path(), home.path(), &env).0.is_empty());

        let p = pending(project.path(), home.path()).unwrap();
        decide(home.path(), &p, false).unwrap();
        assert!(pending(project.path(), home.path()).is_none());
        assert_eq!(servers(project.path(), home.path(), &env), (vec![], vec![]));
    }
}
