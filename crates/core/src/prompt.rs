//! The system prompt: base instructions, the environment, instruction files and the list of skills.
//!
//! Instruction files: each folder contributes its `AGENTS.md`, or its `CLAUDE.md` when it has no `AGENTS.md`, so a
//! project set up for another agent works without a copy. They are read from the repository root down to the
//! working directory; outside a git repository only the working directory's own file is read, so files in unrelated
//! parent folders do not leak in. The global file is `<home>/AGENTS.md`, or `~/.claude/CLAUDE.md` without one.
//! Folders below the working directory are not read up front: when the model reads a file there, the instruction
//! files between it and the working directory are added to that read's result ([`nested_instructions`]).
//!
//! Skills are folders holding a `SKILL.md`. They are found under `.agents/skills` and `.claude/skills` in each
//! folder from the working directory up to the repository root, then `<home>/skills`, `~/.agents/skills` and
//! `~/.claude/skills`; the nearest one wins when two share a name. Only their names, descriptions and paths go in
//! the prompt, and the model reads a skill's file when a task calls for it. The user can also run one with
//! `/skill:<name>`, which puts the skill's text into the message ([`expand_skill_command`]).

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

const BASE: &str = "You are Codezal, a coding agent working in the user's project through tools. \
Work in the working directory unless told otherwise. Read files before changing them, keep changes focused on \
what was asked, and check your work by running the project's own commands when that is cheap. To look around, \
use read, grep, find and ls, not bash: they skip ignored files, never wait for the user's permission, and \
several given at once run together, so call them side by side rather than packing reads into one shell \
command with `;`, `&&`, loops or `$(...)`. Keep bash for running things: builds, tests, git, the project's \
scripts. Commands already run in the working directory; do not start them with a `cd` into it. Use edit for changes to existing files and write for new files or complete rewrites. Use update_plan for work with several \
steps, and send it again each time a step is done, so the user sees where you are. Start a command that does not end on its own (a dev server, a watcher) with bash's run_in_background and \
follow it with bash_output, rather than letting it time out. Use question when a decision is the user's to \
make (an unclear requirement, a choice between approaches), not for permission to run tools or for what you can \
find out yourself. While you work through tool calls, tell the user every few steps, in a sentence or two, what \
you found and what you do next: a long run of tool calls with nothing said looks to them as if nothing is \
happening. When you are done, answer briefly with what you changed and anything left open.";

/// Added to the system prompt when the client starts a turn for news, so a wait need not hold the turn: a
/// command that sleeps or polls for minutes keeps the turn busy, and stops at the command's timeout.
pub const WAITING: &str = "To wait for something outside that takes minutes (CI, a publish, a deploy), do not \
sleep or poll in a command that holds the turn: start a loop that polls for it with bash's run_in_background, \
say what you are waiting for and end your turn; its end wakes you. When there is nothing to poll, set an alarm \
with schedule_wakeup instead.";

/// Added to the system prompt when the client shows pictures in replies, so the model can show the person what it
/// sees instead of describing it.
pub const PICTURES: &str = "The user's window shows pictures in your replies. When seeing something tells more \
than words would (a screenshot of a page or an app you changed, a chart or a diagram you rendered), save it as a \
PNG, JPEG, GIF or WebP file and put it in your reply as Markdown: `![what it shows](/absolute/path/shot.png)`. \
Save it in a temporary folder ($TMPDIR or /tmp) unless it belongs in the project; only files there or in the \
working folder are shown, and pictures from the web are not.";

/// Added to the system prompt while the session is in plan mode.
pub const PLAN_MODE: &str = "Plan mode is on. The user wants a plan before anything is changed: find out what \
the task needs and propose how to do it, but do not do it. No file can be changed now (write and edit are \
refused), and a shell command that does more than read is asked about, so run only what you need to learn. \
Read the code involved and ask the user about choices that are theirs to make, with the question tool, before \
proposing the plan. A request to change something \
is a request to plan that change. End your answer with the plan between <proposed_plan> and </proposed_plan> \
lines, in Markdown: what will change, in which files, in what order, and how the result will be checked. Do \
not ask whether to go ahead: once your answer ends the user is offered to carry the plan out.";

/// Added to a subagent's system prompt while its session is in plan mode.
pub const PLAN_MODE_SUBAGENT: &str = "Plan mode is on: no file can be changed (write and edit are refused), \
and a shell command that does more than read is asked about. Look and report; do not try to change anything.";

/// Largest instruction file read; longer files are cut.
const MAX_AGENTS_BYTES: usize = 32 * 1024;
/// Instruction file names by priority: a folder contributes the first one it has.
pub const INSTRUCTION_NAMES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
/// How deep skill folders are searched for `SKILL.md`, so that skills can be grouped in subfolders.
const MAX_SKILL_DEPTH: usize = 4;
/// Longest skill description put in the prompt.
const MAX_DESCRIPTION_CHARS: usize = 1024;

pub fn git_root(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// The user's home folder, for the files other agents keep there.
pub(crate) fn user_home() -> Option<PathBuf> {
    codezal_store::home_dir()
}

/// Directories searched for instruction files, outermost first.
pub(crate) fn agents_dirs(cwd: &Path) -> Vec<PathBuf> {
    match git_root(cwd) {
        Some(root) => {
            let mut dirs: Vec<PathBuf> = cwd
                .ancestors()
                .take_while(|d| d.starts_with(&root))
                .map(Path::to_path_buf)
                .collect();
            dirs.reverse();
            dirs
        }
        None => vec![cwd.to_path_buf()],
    }
}

/// The instruction file a folder contributes, if any.
fn instruction_file(dir: &Path) -> Option<PathBuf> {
    INSTRUCTION_NAMES
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
}

fn read_capped(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    if text.len() > MAX_AGENTS_BYTES {
        let mut end = MAX_AGENTS_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        return Some(format!("{}\n[cut: the file is longer]", &text[..end]));
    }
    Some(text)
}

fn render_instructions(path: &Path, text: &str) -> String {
    format!(
        "# Instructions from {}\n{}\n",
        path.display(),
        text.trim_end()
    )
}

/// Instruction files the system prompt holds, in the order they go in: the global one, then the repository root
/// down to the working directory.
fn startup_instruction_files(cwd: &Path, home: &Path, user_home: Option<&Path>) -> Vec<PathBuf> {
    let global = [
        Some(home.join("AGENTS.md")),
        user_home.map(|h| h.join(".claude").join("CLAUDE.md")),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file());
    let mut out: Vec<PathBuf> = Vec::new();
    for f in global
        .into_iter()
        .chain(agents_dirs(cwd).iter().filter_map(|d| instruction_file(d)))
    {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// The instruction files the system prompt holds now, in the order they go in: those with something in them.
pub fn instruction_files(cwd: &Path, home: &Path) -> Vec<PathBuf> {
    instruction_files_in(cwd, home, user_home().as_deref())
}

fn instruction_files_in(cwd: &Path, home: &Path, user_home: Option<&Path>) -> Vec<PathBuf> {
    startup_instruction_files(cwd, home, user_home)
        .into_iter()
        .filter(|f| read_capped(f).is_some())
        .collect()
}

/// Instruction files that apply to `file` but are not in the system prompt: those in the folders between the
/// working directory and the file. Files in `loaded` are skipped, and the ones returned are added to it, so each
/// is given to the model once. The result is ready to append to the read's output; empty when there is nothing.
pub fn nested_instructions(cwd: &Path, file: &Path, loaded: &mut HashSet<PathBuf>) -> String {
    let Some(dir) = file.parent() else {
        return String::new();
    };
    // `..` would let a path that starts with the working directory climb out of it.
    if dir == cwd
        || !dir.starts_with(cwd)
        || file.components().any(|c| matches!(c, Component::ParentDir))
    {
        return String::new();
    }
    let mut dirs: Vec<&Path> = dir.ancestors().take_while(|d| *d != cwd).collect();
    dirs.reverse();
    let mut out = String::new();
    for d in dirs {
        let Some(f) = instruction_file(d) else {
            continue;
        };
        // Reading the instruction file itself already shows it.
        if !loaded.insert(f.clone()) || f == file {
            continue;
        }
        if let Some(text) = read_capped(&f) {
            out.push('\n');
            out.push_str(&render_instructions(&f, &text));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The skill's `SKILL.md`.
    pub path: PathBuf,
    /// Left out of the model's list (no description, or `disable-model-invocation: true`); the user can still run
    /// it with `/skill:<name>`.
    pub hidden: bool,
}

/// Splits a Markdown file into its YAML front matter (between `---` lines at the top) and the rest.
pub(crate) fn split_front_matter(text: &str) -> (Option<String>, String) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    if lines.next().map(str::trim_end) != Some("---") {
        return (None, text.to_string());
    }
    let mut front = String::new();
    for line in lines.by_ref() {
        if line.trim_end() == "---" {
            return (Some(front), lines.collect());
        }
        front.push_str(line);
    }
    (None, text.to_string())
}

fn parse_skill(path: &Path) -> Option<Skill> {
    let text = std::fs::read_to_string(path).ok()?;
    let (front, _) = split_front_matter(&text);
    // Front matter is YAML: descriptions are often folded over several lines or quoted.
    let meta: Value = match front {
        Some(f) => match serde_yaml::from_str(&f) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("skipping skill {}: bad front matter: {e}", path.display());
                return None;
            }
        },
        None => Value::Null,
    };
    let field = |k: &str| meta.get(k).and_then(Value::as_str).map(str::trim);
    let folder = path.parent()?.file_name()?.to_string_lossy().into_owned();
    let name = field("name")
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or(folder);
    let description: String = field("description")
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_DESCRIPTION_CHARS)
        .collect();
    let disabled = match meta.get("disable-model-invocation") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "true",
        _ => false,
    };
    Some(Skill {
        name,
        hidden: description.is_empty() || disabled,
        description,
        path: path.into(),
    })
}

fn scan_skills(dir: &Path, depth: usize, out: &mut Vec<Skill>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = e.path();
        // `is_dir` follows links, so linked skill folders count.
        if !path.is_dir() {
            continue;
        }
        let file = path.join("SKILL.md");
        if file.is_file() {
            out.extend(parse_skill(&file));
        } else if depth + 1 < MAX_SKILL_DEPTH {
            scan_skills(&path, depth + 1, out);
        }
    }
}

/// Folders searched for skills, nearest first.
pub(crate) fn skill_dirs(cwd: &Path, home: &Path, user_home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in agents_dirs(cwd).iter().rev() {
        dirs.push(d.join(".agents").join("skills"));
        dirs.push(d.join(".claude").join("skills"));
    }
    dirs.push(home.join("skills"));
    if let Some(h) = user_home {
        dirs.push(h.join(".agents").join("skills"));
        dirs.push(h.join(".claude").join("skills"));
    }
    let mut seen = HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

fn skills_in(cwd: &Path, home: &Path, user_home: Option<&Path>) -> Vec<Skill> {
    let mut out: Vec<Skill> = Vec::new();
    for dir in skill_dirs(cwd, home, user_home) {
        let mut found = Vec::new();
        scan_skills(&dir, 0, &mut found);
        for s in found {
            if !out.iter().any(|o| o.name == s.name) {
                out.push(s);
            }
        }
    }
    out
}

/// The skills turned on ([`crate::skills`]): those offered and run.
pub fn skills(cwd: &Path, home: &Path) -> Vec<Skill> {
    let off = crate::skills::off(home);
    all_skills(cwd, home)
        .into_iter()
        .filter(|s| !off.contains(&s.name))
        .collect()
}

/// Every skill found, those turned off too.
pub fn all_skills(cwd: &Path, home: &Path) -> Vec<Skill> {
    skills_in(cwd, home, user_home().as_deref())
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn system_prompt_in(cwd: &Path, home: &Path, user_home: Option<&Path>) -> String {
    let mut p = String::from(BASE);
    p.push_str(&format!(
        "\n\n# Environment\nWorking directory: {}\nPlatform: {} ({})\nDate: {}\n",
        cwd.display(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        chrono::Local::now().format("%Y-%m-%d"),
    ));
    if cfg!(windows) {
        p.push_str(
            "Shell: the bash tool runs Git for Windows' bash. Use Unix commands and forward slashes; drive C: is \
             also /c there.\n",
        );
    }
    if let Some(root) = git_root(cwd) {
        p.push_str(&format!("Git repository root: {}\n", root.display()));
    }
    for f in startup_instruction_files(cwd, home, user_home) {
        if let Some(text) = read_capped(&f) {
            p.push('\n');
            p.push_str(&render_instructions(&f, &text));
        }
    }
    p.push_str(
        "\nFolders below the working directory may have their own AGENTS.md or CLAUDE.md; when you read a file \
         there, its instructions come with the result. Follow the most specific ones.\n",
    );
    let off = crate::skills::off(home);
    let skills: Vec<Skill> = skills_in(cwd, home, user_home)
        .into_iter()
        .filter(|s| !s.hidden && !off.contains(&s.name))
        .collect();
    if !skills.is_empty() {
        p.push_str(
            "\n# Skills\nSkills hold instructions for particular tasks. When a task matches a skill's description, \
             read its file with read before starting; paths in it are relative to the skill's folder.\n\n\
             <available_skills>\n",
        );
        for s in skills {
            p.push_str(&format!(
                "<skill>\n<name>{}</name>\n<description>{}</description>\n<location>{}</location>\n</skill>\n",
                xml(&s.name),
                xml(&s.description),
                xml(&s.path.display().to_string()),
            ));
        }
        p.push_str("</available_skills>\n");
    }
    p
}

pub fn system_prompt(cwd: &Path, home: &Path) -> String {
    system_prompt_in(cwd, home, user_home().as_deref())
}

/// Adds the instructions the client gave when it opened the session. They go last, after the instruction files:
/// the program driving codezal knows its own task best. They are not cut as files are, since the client chose
/// them and a cut would drop part of what it asked for.
pub fn add_client_instructions(prompt: &mut String, text: &str) {
    prompt.push_str("\n# Instructions from the client that opened this session\n");
    prompt.push_str(text.trim_end());
    prompt.push('\n');
}

/// Expands `/skill:<name> [request]` into the skill's text followed by the request, so the model gets the skill
/// as if the user had pasted it. `None` when `text` is not a skill command; an error when there is no such skill.
pub fn expand_skill_command(text: &str, skills: &[Skill]) -> Option<Result<String, String>> {
    let rest = text.trim_start().strip_prefix("/skill:")?;
    let (name, request) = match rest.split_once(char::is_whitespace) {
        Some((n, r)) => (n, r.trim()),
        None => (rest.trim(), ""),
    };
    let Some(s) = skills.iter().find(|s| s.name == name) else {
        return Some(Err(format!("there is no skill named `{name}`")));
    };
    let text = match std::fs::read_to_string(&s.path) {
        Ok(t) => t,
        Err(e) => return Some(Err(format!("cannot read {}: {e}", s.path.display()))),
    };
    let (_, body) = split_front_matter(&text);
    let dir = s.path.parent().unwrap_or(Path::new("/"));
    let mut out = format!(
        "<skill name=\"{}\" location=\"{}\">\nPaths in this skill are relative to {}.\n\n{}\n</skill>",
        xml(&s.name),
        xml(&s.path.display().to_string()),
        dir.display(),
        body.trim()
    );
    if !request.is_empty() {
        out.push_str("\n\n");
        out.push_str(request);
    }
    Some(Ok(out))
}

/// The skills as ACP commands (`available_commands_update`), so clients can offer `/skill:<name>`.
pub fn skill_commands(skills: &[Skill]) -> Vec<Value> {
    skills
        .iter()
        .map(|s| {
            json!({
                "name": format!("skill:{}", s.name),
                "description": if s.description.is_empty() { "Run this skill" } else { s.description.as_str() },
                "input": {"hint": "what to do (optional)"},
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn reads_agents_files_from_repo_root_down_and_lists_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path();
        write(&outside.join("AGENTS.md"), "OUTSIDE");
        let repo = outside.join("repo");
        let sub = repo.join("sub");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&repo.join("AGENTS.md"), "ROOT");
        write(&sub.join("AGENTS.md"), "SUB");
        write(
            &repo.join(".agents/skills/deploy/SKILL.md"),
            "---\nname: deploy\ndescription: Ship it\n---\nbody",
        );
        let home = tmp.path().join("home");
        let p = system_prompt_in(&sub, &home, None);
        assert!(!p.contains("OUTSIDE"));
        assert!(p.find("ROOT").unwrap() < p.find("SUB").unwrap());
        assert!(p.contains("<name>deploy</name>\n<description>Ship it</description>"));
    }

    #[test]
    fn outside_a_repo_only_the_cwd_file_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("AGENTS.md"), "PARENT");
        let cwd = tmp.path().join("w");
        std::fs::create_dir_all(&cwd).unwrap();
        assert!(!system_prompt_in(&cwd, &tmp.path().join("h"), None).contains("PARENT"));
    }

    #[test]
    fn claude_md_is_read_where_there_is_no_agents_md() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let sub = repo.join("sub");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&repo.join("AGENTS.md"), "ROOT AGENTS");
        write(&repo.join("CLAUDE.md"), "ROOT CLAUDE");
        write(&sub.join("CLAUDE.md"), "SUB CLAUDE");
        let user = tmp.path().join("user");
        write(&user.join(".claude/CLAUDE.md"), "USER CLAUDE");
        let home = tmp.path().join("home");
        let p = system_prompt_in(&sub, &home, Some(&user));
        assert!(p.contains("ROOT AGENTS") && !p.contains("ROOT CLAUDE"));
        assert!(p.contains("SUB CLAUDE"));
        assert!(p.contains("USER CLAUDE"));
        // Codezal's own global file replaces the other agent's.
        write(&home.join("AGENTS.md"), "HOME AGENTS");
        let p = system_prompt_in(&sub, &home, Some(&user));
        assert!(p.contains("HOME AGENTS") && !p.contains("USER CLAUDE"));
        assert!(p.find("HOME AGENTS").unwrap() < p.find("ROOT AGENTS").unwrap());
    }

    #[test]
    fn the_listed_instruction_files_are_those_the_prompt_holds() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let sub = repo.join("sub");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&repo.join("AGENTS.md"), "ROOT");
        write(&repo.join("CLAUDE.md"), "SHADOWED");
        // An empty file adds nothing to the prompt, so it is not listed.
        write(&sub.join("AGENTS.md"), "  \n");
        let home = tmp.path().join("home");
        write(&home.join("AGENTS.md"), "HOME");
        assert_eq!(
            instruction_files_in(&sub, &home, None),
            [home.join("AGENTS.md"), repo.join("AGENTS.md")]
        );
    }

    #[test]
    fn reading_below_the_working_directory_brings_that_folder_s_instructions_once() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("repo");
        write(&cwd.join("AGENTS.md"), "TOP");
        write(&cwd.join("pkg/AGENTS.md"), "PKG");
        write(&cwd.join("pkg/core/CLAUDE.md"), "CORE");
        write(&cwd.join("pkg/core/src/lib.rs"), "");
        let mut loaded = HashSet::new();
        let first = nested_instructions(&cwd, &cwd.join("pkg/core/src/lib.rs"), &mut loaded);
        assert!(!first.contains("TOP"));
        assert!(first.find("PKG").unwrap() < first.find("CORE").unwrap());
        let again = nested_instructions(&cwd, &cwd.join("pkg/core/x.rs"), &mut loaded);
        assert_eq!(again, "");
        assert_eq!(
            nested_instructions(&cwd, &cwd.join("a.rs"), &mut loaded),
            ""
        );
        assert_eq!(
            nested_instructions(&cwd, &cwd.join("../elsewhere/b.rs"), &mut HashSet::new()),
            ""
        );
        // Reading an instruction file shows it already; it is not added a second time.
        let mut loaded = HashSet::new();
        let own = nested_instructions(&cwd, &cwd.join("pkg/AGENTS.md"), &mut loaded);
        assert_eq!(own, "");
        assert!(loaded.contains(&cwd.join("pkg/AGENTS.md")));
    }

    #[test]
    fn skills_are_found_near_first_and_hidden_ones_left_out_of_the_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let sub = repo.join("app");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        write(
            &repo.join(".claude/skills/review/SKILL.md"),
            "---\nname: review\ndescription: >\n  Review a change\n  before merging\n---\nROOT REVIEW",
        );
        write(
            &sub.join(".agents/skills/review/SKILL.md"),
            "---\ndescription: \"Nearer: review\"\n---\nAPP REVIEW",
        );
        write(
            &repo.join(".agents/skills/group/release/SKILL.md"),
            "---\ndescription: Cut a release\ndisable-model-invocation: true\n---\n",
        );
        write(
            &repo.join(".agents/skills/bare/SKILL.md"),
            "no front matter",
        );
        write(
            &repo.join(".agents/skills/broken/SKILL.md"),
            "---\ndescription: [unclosed\n---\n",
        );
        let user = tmp.path().join("user");
        write(
            &user.join(".claude/skills/global/SKILL.md"),
            "---\ndescription: From the user\n---\n",
        );
        let home = tmp.path().join("home");
        let all = skills_in(&sub, &home, Some(&user));
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["review", "bare", "release", "global"]);
        assert_eq!(all[0].description, "Nearer: review");
        assert!(all[1].hidden && all[2].hidden && !all[3].hidden);
        let p = system_prompt_in(&sub, &home, Some(&user));
        assert!(p.contains("Nearer: review") && p.contains("From the user"));
        assert!(!p.contains("Cut a release") && !p.contains("<name>bare</name>"));
    }

    #[test]
    fn skill_commands_put_the_skill_into_the_message() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("deploy/SKILL.md");
        write(&path, "---\ndescription: Ship\n---\nRun ./ship.sh\n");
        let skills = vec![parse_skill(&path).unwrap()];
        assert!(expand_skill_command("hello", &skills).is_none());
        let out = expand_skill_command("/skill:deploy to staging", &skills)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("<skill name=\"deploy\""));
        assert!(out.contains("Run ./ship.sh\n</skill>\n\nto staging"));
        assert!(!out.contains("description: Ship"));
        assert!(expand_skill_command("/skill:nope", &skills)
            .unwrap()
            .is_err());
        assert_eq!(skill_commands(&skills)[0]["name"], "skill:deploy");
    }

    #[test]
    fn the_clients_instructions_come_after_the_instruction_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, cwd) = (tmp.path().join("h"), tmp.path().join("w"));
        write(&cwd.join("AGENTS.md"), "PROJECT");
        let mut p = system_prompt_in(&cwd, &home, None);
        add_client_instructions(&mut p, "CLIENT\n\n");
        assert!(p.find("PROJECT").unwrap() < p.find("CLIENT").unwrap());
        assert!(p.ends_with("# Instructions from the client that opened this session\nCLIENT\n"));
    }
}
