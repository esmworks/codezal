//! Rules that allow or refuse tool calls beyond one session.
//!
//! They come from the config file's `permissions`, which hold everywhere, and from the answers "always" and "never"
//! given in a project, kept in `<home>/permissions.json` under the project's folder (its repository, or the folder
//! itself outside one), and from the project's settings ([`crate::config::project_settings`]): a project's own
//! `.codezal/config.json` may add refusals, never permissions, since a repository should not be able to make
//! codezal run something unasked by being opened; the config file's `projects` entries may add both.
//!
//! A rule is a tool's name (`edit`), a shell command's first words (`bash(git push *)`, `bash(git status)` for
//! that command alone), a site `web_fetch` reads (`web_fetch(docs.rs)`) or a folder outside the working one
//! (`folder(/data/shared)`). A refusal holds in every mode; a permission spares the question in `ask` mode.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use codezal_tools::command;
use serde::{Deserialize, Serialize};

pub const FILE: &str = "permissions.json";

/// The tool shell command rules belong to, and the one site rules belong to.
const SHELL: &str = "bash";
const FETCH: &str = "web_fetch";

/// Rules as they are written, in a config file or under a project in `permissions.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lists {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Rule {
    Tool(String),
    Command(command::Rule),
    Site(String),
    Folder(PathBuf),
}

impl Rule {
    pub fn parse(text: &str) -> Result<Rule, String> {
        let text = text.trim();
        let Some((name, rest)) = text.split_once('(') else {
            let plain = !text.is_empty()
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
            return if plain {
                Ok(Rule::Tool(text.to_string()))
            } else {
                Err(format!("`{text}` is not a rule"))
            };
        };
        let Some(inner) = rest.strip_suffix(')') else {
            return Err(format!("`{text}` misses its closing `)`"));
        };
        match name.trim() {
            SHELL => command::Rule::parse(inner)
                .map(Rule::Command)
                .ok_or_else(|| format!("`{text}`: `{inner}` is not a command's words")),
            FETCH if !inner.trim().is_empty() => Ok(Rule::Site(inner.trim().to_lowercase())),
            "folder" if Path::new(inner.trim()).is_absolute() => {
                Ok(Rule::Folder(crate::folders::real(Path::new(inner.trim()))))
            }
            "folder" => Err(format!("`{text}`: a folder rule needs an absolute path")),
            other => Err(format!(
                "`{text}`: rules name {SHELL}(…), {FETCH}(…), folder(…) or a tool, not `{other}(…)`"
            )),
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rule::Tool(name) => f.write_str(name),
            Rule::Command(r) => write!(f, "{SHELL}({r})"),
            Rule::Site(site) => write!(f, "{FETCH}({site})"),
            Rule::Folder(path) => write!(f, "folder({})", path.display()),
        }
    }
}

/// What a call does, as rules see it.
pub struct Call<'a> {
    pub tool: &'a str,
    /// The simple commands it runs, for the shell tool; `None` when they cannot be told.
    pub commands: Option<&'a [Vec<String>]>,
    pub site: Option<&'a str>,
    /// Every place it names, inside the working folder or not.
    pub paths: &'a [PathBuf],
}

/// What the refusals say about a call.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// A refusal covers it, which is named.
    Refused(String),
    /// A command whose parts cannot be told while commands are refused: it is asked about, even in full access.
    Ask,
    Free,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rules {
    pub allow: Vec<Rule>,
    pub deny: Vec<Rule>,
}

impl Rules {
    /// Rules from written lists; a rule that does not read is left out and said why.
    pub fn read(lists: &Lists, from: &str, problems: &mut Vec<String>) -> Rules {
        let mut parse = |texts: &[String]| {
            texts
                .iter()
                .filter_map(|t| {
                    Rule::parse(t)
                        .map_err(|e| problems.push(format!("{from}: {e}; it was left out")))
                        .ok()
                })
                .collect::<Vec<_>>()
        };
        Rules {
            allow: parse(&lists.allow),
            deny: parse(&lists.deny),
        }
    }

    pub fn extend(&mut self, other: Rules) {
        self.allow.extend(other.allow);
        self.deny.extend(other.deny);
    }

    pub fn verdict(&self, call: &Call) -> Verdict {
        for rule in &self.deny {
            let hit = match rule {
                Rule::Tool(name) => name == call.tool,
                Rule::Command(r) => match call.commands {
                    Some(commands) => commands.iter().any(|c| r.covers(c)),
                    None if call.tool == SHELL => return Verdict::Ask,
                    None => false,
                },
                Rule::Site(site) => call.site == Some(site.as_str()),
                Rule::Folder(folder) => call.paths.iter().any(|p| p.starts_with(folder)),
            };
            if hit {
                return Verdict::Refused(rule.to_string());
            }
        }
        Verdict::Free
    }

    pub fn allows_tool(&self, tool: &str) -> bool {
        self.allow
            .iter()
            .any(|r| matches!(r, Rule::Tool(t) if t == tool))
    }

    pub fn allows_command(&self, command: &[String]) -> bool {
        self.allow
            .iter()
            .any(|r| matches!(r, Rule::Command(c) if c.covers(command)))
    }

    pub fn allows_site(&self, site: &str) -> bool {
        self.allow
            .iter()
            .any(|r| matches!(r, Rule::Site(s) if s == site))
    }

    pub fn allows_folder(&self, path: &Path) -> bool {
        self.allow
            .iter()
            .any(|r| matches!(r, Rule::Folder(f) if path.starts_with(f)))
    }
}

/// The folder a project's rules are kept under: its repository, or `cwd` outside one.
pub fn project(cwd: &Path) -> PathBuf {
    let root = crate::prompt::git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    crate::folders::real(&root)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    projects: BTreeMap<String, Lists>,
}

fn read_stored(home: &Path) -> Result<Stored> {
    let path = home.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Stored::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Every rule for a session in `cwd`: the config file's, the answers kept for its project, and the refusals of
/// its project's `.codezal/config.json`. Rules that do not read are left out, with a line saying why.
pub fn load(config: &crate::config::Config, cwd: &Path) -> (Rules, Vec<String>) {
    let mut problems = Vec::new();
    let mut rules = config.permissions.clone();
    let root = project(cwd);
    match read_stored(&config.home) {
        Ok(stored) => {
            if let Some(lists) = stored.projects.get(&root.display().to_string()) {
                let from = config.home.join(FILE).display().to_string();
                rules.extend(Rules::read(lists, &from, &mut problems));
            }
        }
        Err(e) => problems.push(format!("{e:#}; its rules were left out")),
    }
    let (project, project_problems) = crate::config::project_settings(config, cwd);
    problems.extend(project_problems);
    rules.extend(project.permissions);
    (rules, problems)
}

/// Keeps rules for the project of `cwd`, as an answer "always" or "never" made them.
pub fn remember(home: &Path, cwd: &Path, allow: &[Rule], deny: &[Rule]) -> Result<()> {
    std::fs::create_dir_all(home)?;
    let _turn = crate::auth::Turn::take(home, FILE)?;
    let mut stored = read_stored(home)?;
    let lists = stored
        .projects
        .entry(project(cwd).display().to_string())
        .or_default();
    for (list, rules) in [(&mut lists.allow, allow), (&mut lists.deny, deny)] {
        for r in rules {
            let text = r.to_string();
            if !list.contains(&text) {
                list.push(text);
            }
        }
    }
    let path = home.join(FILE);
    let tmp = home.join(format!(".{FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&stored)? + "\n")?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(c: &str) -> Vec<Vec<String>> {
        command::split(c).unwrap()
    }

    #[test]
    fn rules_read_as_they_are_written() {
        for text in [
            "edit",
            "bash(git push *)",
            "bash(git status)",
            "web_fetch(docs.rs)",
            "mcp__github__create_issue",
        ] {
            assert_eq!(Rule::parse(text).unwrap().to_string(), text);
        }
        for bad in [
            "",
            "bash(git push",
            "bash(a && b)",
            "folder(relative)",
            "read(x)",
            "two words",
        ] {
            assert!(Rule::parse(bad).is_err(), "{bad}");
        }
        let mut problems = Vec::new();
        let rules = Rules::read(
            &Lists {
                allow: vec!["edit".into(), "nope(".into()],
                deny: vec![],
            },
            "config.json",
            &mut problems,
        );
        assert_eq!(rules.allow, [Rule::Tool("edit".into())]);
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    /// A folder rule needs an absolute path, which on Windows starts with a drive.
    const SECRET: &str = if cfg!(windows) {
        "C:/secret"
    } else {
        "/secret"
    };

    #[test]
    fn a_refusal_covers_a_call_by_its_tool_commands_site_or_folders() {
        let folder_rule = format!("folder({SECRET})");
        let rules = Rules {
            allow: vec![],
            deny: [
                "write",
                "bash(git push *)",
                "web_fetch(evil.test)",
                &folder_rule,
            ]
            .iter()
            .map(|t| Rule::parse(t).unwrap())
            .collect(),
        };
        let call = |tool, commands: Option<&[Vec<String>]>, site, paths: &[PathBuf]| {
            rules.verdict(&Call {
                tool,
                commands,
                site,
                paths,
            })
        };
        assert_eq!(
            call("write", None, None, &[]),
            Verdict::Refused("write".into())
        );
        assert_eq!(call("edit", None, None, &[]), Verdict::Free);
        let push = words("cargo test && git push origin");
        assert_eq!(
            call("bash", Some(&push), None, &[]),
            Verdict::Refused("bash(git push *)".into())
        );
        assert_eq!(
            call("bash", Some(&words("git status")), None, &[]),
            Verdict::Free
        );
        // Commands that cannot be told apart are asked about.
        assert_eq!(call("bash", None, None, &[]), Verdict::Ask);
        assert_eq!(
            call("web_fetch", None, Some("evil.test"), &[]),
            Verdict::Refused("web_fetch(evil.test)".into())
        );
        let inside = folder_real(&format!("{SECRET}/a.txt"));
        assert_eq!(
            call("read", None, None, &[inside]),
            Verdict::Refused(format!("folder({})", folder_real(SECRET).display()))
        );
    }

    fn folder_real(p: &str) -> PathBuf {
        crate::folders::real(Path::new(p))
    }

    #[test]
    fn answers_are_kept_by_project_and_read_back() {
        let home = tempfile::tempdir().unwrap();
        let project_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(project_dir.path().join(".git")).unwrap();
        let sub = project_dir.path().join("src");
        std::fs::create_dir(&sub).unwrap();
        let push = Rule::parse("bash(git push *)").unwrap();
        let edit = Rule::parse("edit").unwrap();
        remember(
            home.path(),
            &sub,
            std::slice::from_ref(&edit),
            std::slice::from_ref(&push),
        )
        .unwrap();
        remember(
            home.path(),
            project_dir.path(),
            std::slice::from_ref(&edit),
            &[],
        )
        .unwrap();
        let config = crate::config::Config::for_tests(home.path());
        let (rules, problems) = load(&config, project_dir.path());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(rules.allow, [edit]);
        assert_eq!(rules.deny, [push]);
        // Another project has none of them.
        let other = tempfile::tempdir().unwrap();
        assert_eq!(load(&config, other.path()).0, Rules::default());
    }
}
