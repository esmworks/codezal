//! The system prompt: base instructions, the environment, AGENTS.md files and the list of skills.
//!
//! AGENTS.md files are read from the repository root down to the working directory; outside a git repository
//! only the working directory's own file is read, so files in unrelated parent folders do not leak in. Skills are
//! folders with a SKILL.md under `.agents/skills/` in the repository root and under `<home>/skills/`; only their
//! names and descriptions go in the prompt, and the model reads the file when it needs it.

use std::path::{Path, PathBuf};

const BASE: &str = "You are Codezal, a coding agent working in the user's project through tools. \
Work in the working directory unless told otherwise. Read files before changing them, keep changes focused on \
what was asked, and check your work by running the project's own commands when that is cheap. Prefer edit_file \
for small changes and write_file for new files. Use update_plan for work with several steps. When you are done, \
answer briefly with what you changed and anything left open.";

/// Largest AGENTS.md read; longer files are cut.
const MAX_AGENTS_BYTES: usize = 32 * 1024;

pub fn git_root(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Directories searched for AGENTS.md, outermost first.
fn agents_dirs(cwd: &Path) -> Vec<PathBuf> {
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

#[derive(Debug, Clone, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
}

/// Reads `name:` and `description:` from a SKILL.md front matter block.
fn parse_skill(path: &Path) -> Option<Skill> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut name = None;
    let mut description = None;
    let mut lines = text.lines();
    if lines.next()?.trim() == "---" {
        for line in lines {
            if line.trim() == "---" {
                break;
            }
            if let Some(v) = line.strip_prefix("name:") {
                name = Some(v.trim().trim_matches('"').to_string());
            } else if let Some(v) = line.strip_prefix("description:") {
                description = Some(v.trim().trim_matches('"').to_string());
            }
        }
    }
    let fallback = path.parent()?.file_name()?.to_string_lossy().into_owned();
    Some(Skill {
        name: name.unwrap_or(fallback),
        description: description.unwrap_or_default(),
        path: path.into(),
    })
}

pub fn skills(cwd: &Path, home: &Path) -> Vec<Skill> {
    let project = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let mut out: Vec<Skill> = Vec::new();
    for base in [project.join(".agents").join("skills"), home.join("skills")] {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        let mut found: Vec<Skill> = entries
            .flatten()
            .filter_map(|e| parse_skill(&e.path().join("SKILL.md")))
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        for s in found {
            if !out.iter().any(|o| o.name == s.name) {
                out.push(s);
            }
        }
    }
    out
}

pub fn system_prompt(cwd: &Path, home: &Path) -> String {
    let mut p = String::from(BASE);
    p.push_str(&format!(
        "\n\n# Environment\nWorking directory: {}\nPlatform: {} ({})\nDate: {}\n",
        cwd.display(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        chrono::Local::now().format("%Y-%m-%d"),
    ));
    if let Some(root) = git_root(cwd) {
        p.push_str(&format!("Git repository root: {}\n", root.display()));
    }
    let mut files: Vec<PathBuf> = vec![home.join("AGENTS.md")];
    files.extend(agents_dirs(cwd).into_iter().map(|d| d.join("AGENTS.md")));
    for f in files {
        if let Some(text) = read_capped(&f) {
            p.push_str(&format!(
                "\n# Instructions from {}\n{}\n",
                f.display(),
                text.trim_end()
            ));
        }
    }
    let skills = skills(cwd, home);
    if !skills.is_empty() {
        p.push_str(
            "\n# Skills\nRead a skill's file with read_file before doing a task it covers.\n",
        );
        for s in skills {
            p.push_str(&format!(
                "- {}: {} ({})\n",
                s.name,
                s.description,
                s.path.display()
            ));
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_agents_files_from_repo_root_down_and_lists_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path();
        std::fs::write(outside.join("AGENTS.md"), "OUTSIDE").unwrap();
        let repo = outside.join("repo");
        let sub = repo.join("sub");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(repo.join("AGENTS.md"), "ROOT").unwrap();
        std::fs::write(sub.join("AGENTS.md"), "SUB").unwrap();
        let skill = repo.join(".agents/skills/deploy");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: deploy\ndescription: Ship it\n---\nbody",
        )
        .unwrap();
        let home = tmp.path().join("home");
        let p = system_prompt(&sub, &home);
        assert!(!p.contains("OUTSIDE"));
        assert!(p.find("ROOT").unwrap() < p.find("SUB").unwrap());
        assert!(p.contains("- deploy: Ship it"));
    }

    #[test]
    fn outside_a_repo_only_the_cwd_file_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("AGENTS.md"), "PARENT").unwrap();
        let cwd = tmp.path().join("w");
        std::fs::create_dir_all(&cwd).unwrap();
        assert!(!system_prompt(&cwd, &tmp.path().join("h")).contains("PARENT"));
    }
}
