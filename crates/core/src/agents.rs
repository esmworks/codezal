//! Subagents the model can hand a task to: what each is for, which tools it gets and what its prompt adds.
//!
//! A definition is a Markdown file with front matter: `name` (the file's name without `.md` when missing),
//! `description` (required: the model picks an agent by it, so a file without one is skipped), `tools` (a list,
//! or names separated by commas; all of the parent's tools when missing) and `model` (the parent's when missing
//! or `inherit`). The body is added to the normal system prompt rather than replacing it, so the subagent keeps
//! the environment, the instruction files and the skills.
//!
//! Files are found under `.agents/agents` and `.claude/agents` in each folder from the working directory up to
//! the repository root, then `<home>/agents`, `~/.agents/agents` and `~/.claude/agents`; the nearest wins when two
//! share a name, and a file can replace a built-in agent by taking its name. Project agents need no approval,
//! unlike project MCP servers: a definition is only a prompt, and the tools it uses still ask as the session's
//! mode says.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::prompt::{agents_dirs, split_front_matter, user_home};

/// How deep definition folders are searched, for agents grouped in subfolders.
const MAX_DEPTH: usize = 4;
const MAX_DESCRIPTION_CHARS: usize = 1024;

/// Said to every subagent, before its own instructions: it works for another agent, not for the person, and
/// only its last message is seen.
const SUBAGENT_PREAMBLE: &str = "You are working as a subagent: another agent gave you the task in the first \
message and sees only your final message, not your tool calls or anything you wrote before it. Do the task \
without asking questions, since nobody will answer them. End with a complete answer that stands on its own: what \
you found or did, with file paths and line numbers where they help.";

#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub name: String,
    pub description: String,
    /// The tools it may use, by name; `None` for all of the parent's.
    pub tools: Option<Vec<String>>,
    /// The model it runs on; `None` for the parent's.
    pub model: Option<String>,
    /// Model calls it gets for a task; `None` for `subagentMaxIterations`.
    pub steps: Option<u32>,
    /// Added to the system prompt.
    pub prompt: String,
    /// Its file; `None` for a built-in agent.
    pub path: Option<PathBuf>,
}

impl Agent {
    /// The subagent's system prompt: the parent's kind of prompt, then what every subagent is told, then its own
    /// instructions.
    pub fn system_prompt(&self, base: &str) -> String {
        let mut s = format!("{base}\n\n{SUBAGENT_PREAMBLE}");
        let own = self.prompt.trim();
        if !own.is_empty() {
            s.push_str("\n\n");
            s.push_str(own);
        }
        s
    }
}

fn builtin() -> Vec<Agent> {
    vec![
        Agent {
            name: "general".into(),
            description: "General-purpose agent for a task with several steps: researching a question, \
                searching code, making a change. Use it to keep a long search out of your own context, or to run \
                independent tasks at the same time."
                .into(),
            tools: None,
            model: None,
            steps: None,
            prompt: String::new(),
            path: None,
        },
        Agent {
            name: "explore".into(),
            description: "Fast read-only agent for finding things in the codebase: files by name, code by \
                keyword, how a part works. It cannot change files or run commands. Say how thorough to be."
                .into(),
            tools: Some(["read", "grep", "find", "ls"].map(String::from).to_vec()),
            model: None,
            steps: None,
            prompt: "You can read and search files but not change them or run commands. Search broadly first, \
                then read what matters; report what you found with paths, not whole files."
                .into(),
            path: None,
        },
    ]
}

/// The built-in read-only agent, whatever a definition of the same name says: for work the agent starts by
/// itself, which a definition must not widen.
pub(crate) fn reader() -> Option<Agent> {
    builtin().into_iter().find(|a| a.name == "explore")
}

/// A tool name as other agents' definitions write it, for the same tool here. Names not in the table are kept
/// as they are: MCP tools and this agent's own names.
fn tool_name(name: &str) -> String {
    match name {
        "Read" => "read",
        "Write" => "write",
        "Edit" | "MultiEdit" => "edit",
        "Bash" => "bash",
        "Grep" => "grep",
        "Glob" => "find",
        "LS" => "ls",
        "TodoWrite" => "update_plan",
        "WebFetch" => "web_fetch",
        "WebSearch" => "web_search",
        other => other,
    }
    .to_string()
}

fn tools_field(v: &Value) -> Option<Vec<String>> {
    let names: Vec<String> = match v {
        Value::String(s) => s.split(',').map(|t| t.trim().to_string()).collect(),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(|t| t.trim().to_string())
            .collect(),
        _ => return None,
    };
    let mut out: Vec<String> = Vec::new();
    for n in names.iter().filter(|n| !n.is_empty()).map(|n| tool_name(n)) {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    Some(out)
}

/// Logs why a definition file is skipped, once per file and reason: definitions are read again for every model
/// call, and one stray file would otherwise fill the log.
fn warn_once(path: &Path, why: &str) {
    static WARNED: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());
    let Ok(mut warned) = WARNED.lock() else {
        return;
    };
    let key = (path.to_path_buf(), why.to_string());
    if !warned.contains(&key) {
        tracing::warn!("skipping agent {}: {why}", path.display());
        warned.push(key);
    }
}

fn parse(path: &Path) -> Option<Agent> {
    let text = std::fs::read_to_string(path).ok()?;
    let (front, body) = split_front_matter(&text);
    let meta: Value = match front.map(|f| serde_yaml::from_str(&f)) {
        Some(Ok(v)) => v,
        Some(Err(e)) => {
            warn_once(path, &format!("bad front matter: {e}"));
            return None;
        }
        None => Value::Null,
    };
    let field = |k: &str| {
        meta.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let name = field("name")
        .map(str::to_string)
        .or_else(|| Some(path.file_stem()?.to_string_lossy().into_owned()))?;
    let description: String = field("description")
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_DESCRIPTION_CHARS)
        .collect();
    if description.is_empty() {
        warn_once(path, "it has no description");
        return None;
    }
    Some(Agent {
        name,
        description,
        tools: meta.get("tools").and_then(tools_field),
        model: field("model")
            .filter(|m| *m != "inherit")
            .map(str::to_string),
        steps: meta
            .get("steps")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .map(|n| n.min(u64::from(u32::MAX)) as u32),
        prompt: body.trim().to_string(),
        path: Some(path.into()),
    })
}

fn scan(dir: &Path, depth: usize, out: &mut Vec<Agent>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        if path.is_dir() {
            if depth + 1 < MAX_DEPTH {
                scan(&path, depth + 1, out);
            }
        } else if name.ends_with(".md") {
            out.extend(parse(&path));
        }
    }
}

fn dirs(cwd: &Path, home: &Path, user_home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in agents_dirs(cwd).iter().rev() {
        dirs.push(d.join(".agents").join("agents"));
        dirs.push(d.join(".claude").join("agents"));
    }
    dirs.push(home.join("agents"));
    if let Some(h) = user_home {
        dirs.push(h.join(".agents").join("agents"));
        dirs.push(h.join(".claude").join("agents"));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

fn agents_in(cwd: &Path, home: &Path, user_home: Option<&Path>) -> Vec<Agent> {
    let mut out: Vec<Agent> = Vec::new();
    for dir in dirs(cwd, home, user_home) {
        let mut found = Vec::new();
        scan(&dir, 0, &mut found);
        for a in found {
            if !out.iter().any(|o| o.name == a.name) {
                out.push(a);
            }
        }
    }
    for a in builtin() {
        if !out.iter().any(|o| o.name == a.name) {
            out.push(a);
        }
    }
    out
}

/// The agents available in `cwd`: definition files, nearest first, then the built-in ones not replaced.
pub fn agents(cwd: &Path, home: &Path) -> Vec<Agent> {
    agents_in(cwd, home, user_home().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn definitions_are_found_near_first_and_can_replace_built_in_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let cwd = repo.join("sub");
        let home = tmp.path().join("home");
        let user = tmp.path().join("user");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();

        write(
            &cwd.join(".claude/agents/reviewer.md"),
            "---\nname: reviewer\ndescription: >\n  Reviews a diff\n  for bugs.\ntools: Read, Grep, Glob, Bash, \
             mcp__gh__pr\nmodel: inherit\n---\n\nYou review code.\n",
        );
        // Farther away, same name: the nearer one wins.
        write(
            &repo.join(".agents/agents/reviewer.md"),
            "---\ndescription: farther\n---\nx",
        );
        // The name comes from the file when the front matter has none; a list works for tools.
        write(
            &home.join("agents/team/planner.md"),
            "---\ndescription: Plans work\ntools: [read, ls]\nmodel: big-model\nsteps: 15\n---\nPlan.",
        );
        write(
            &home.join("agents/notes.md"),
            "No front matter, so no description.",
        );
        write(
            &user.join(".claude/agents/explore.md"),
            "---\nname: explore\ndescription: My own explorer\n---\nLook around.",
        );

        let all = agents_in(&cwd, &home, Some(&user));
        let names: Vec<&str> = all.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["reviewer", "planner", "explore", "general"]);

        let r = &all[0];
        assert_eq!(r.description, "Reviews a diff for bugs.");
        assert_eq!(
            r.tools.as_deref().unwrap(),
            ["read", "grep", "find", "bash", "mcp__gh__pr"]
        );
        assert_eq!(r.model, None);
        assert_eq!(r.prompt, "You review code.");
        assert!(r.path.as_ref().unwrap().starts_with(&cwd));

        assert_eq!(all[1].tools.as_deref().unwrap(), ["read", "ls"]);
        assert_eq!(all[1].model.as_deref(), Some("big-model"));
        assert_eq!(all[1].steps, Some(15));
        assert_eq!(r.steps, None);
        assert_eq!(all[2].description, "My own explorer");
        assert_eq!(all[3].tools, None);
    }

    #[test]
    fn built_in_agents_and_the_subagent_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        let all = agents_in(tmp.path(), tmp.path(), None);
        let explore = all.iter().find(|a| a.name == "explore").unwrap();
        assert_eq!(
            explore.tools.as_deref().unwrap(),
            ["read", "grep", "find", "ls"]
        );
        let p = explore.system_prompt("BASE");
        assert!(
            p.starts_with("BASE\n\nYou are working as a subagent"),
            "{p}"
        );
        assert!(p.ends_with("not whole files."), "{p}");

        let general = all.iter().find(|a| a.name == "general").unwrap();
        assert!(general.system_prompt("BASE").ends_with("where they help."));
    }
}
