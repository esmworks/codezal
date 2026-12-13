//! Memory: what the agent learned in earlier sessions, kept as Markdown notes it reads again in later ones.
//!
//! There are two folders: `<home>/memory/global` for everything, and `<home>/memory/projects/<project>` for the
//! repository the session works in (its working folder outside one), named after its path. Each note is a file
//! with front matter (`name`, `description`, `type`: user, feedback, project or reference) and the fact as its
//! body; `MEMORY.md` in each folder lists the notes, one line each. The system prompt gets both lists, cut at
//! [`MAX_INDEX_BYTES`], and where the folders are; the model reads a note when its line is relevant, and saves one
//! with the write and edit tools, under the session's mode like any other file. `"memory": false` in the
//! configuration leaves all of it out.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::prompt::split_front_matter;

pub const INDEX: &str = "MEMORY.md";
pub const TYPES: [&str; 4] = ["user", "feedback", "project", "reference"];
/// Largest part of an index put in the system prompt.
const MAX_INDEX_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    Global,
    Project,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    /// Its file's name in its folder.
    pub file: String,
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub body: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Front {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default, rename = "type")]
    kind: String,
}

pub fn root(home: &Path) -> PathBuf {
    home.join("memory")
}

/// The project a working folder belongs to: its repository, or the folder itself outside one.
fn project(cwd: &Path) -> PathBuf {
    let cwd = crate::folders::real(cwd);
    let root = crate::prompt::git_root(&cwd).unwrap_or(cwd);
    // A chat working in a worktree of the project keeps the project's memory, not one of its own.
    PathBuf::from(codezal_worktree::project_of(&root.to_string_lossy()))
}

/// A path as one folder name: every character that is not a letter, a digit, `.` or `_` becomes `-`.
fn slug(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

pub fn dir(home: &Path, cwd: &Path, scope: Scope) -> PathBuf {
    match scope {
        Scope::Global => root(home).join("global"),
        Scope::Project => root(home).join("projects").join(slug(&project(cwd))),
    }
}

/// The note files of a folder, by name; notes not in its index are listed too.
pub fn notes(dir: &Path) -> Vec<Note> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Note> = entries
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            if !file.ends_with(".md") || file == INDEX || file.starts_with('.') {
                return None;
            }
            let text = std::fs::read_to_string(e.path()).ok()?;
            let (front, body) = split_front_matter(&text);
            let front: Front = front
                .and_then(|f| serde_yaml::from_str(&f).ok())
                .unwrap_or_default();
            Some(Note {
                name: if front.name.trim().is_empty() {
                    file.trim_end_matches(".md").to_string()
                } else {
                    front.name.trim().to_string()
                },
                description: front.description.trim().to_string(),
                kind: front.kind.trim().to_string(),
                body: body.trim().to_string(),
                file,
            })
        })
        .collect();
    out.sort_by_key(|n| n.name.to_lowercase());
    out
}

/// A file name for a note named `name`: its letters and digits, lower case, joined by `-`.
fn file_for(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-');
    let s: String = s.chars().take(60).collect();
    format!("{}.md", if s.is_empty() { "note" } else { &s })
}

/// Whether `file` names a note in its folder and nothing else: a bare `.md` name, not the index.
fn plain_file(file: &str) -> bool {
    file.ends_with(".md")
        && file.len() > 3
        && file != INDEX
        && !file.starts_with('.')
        && !file.contains(['/', '\\'])
        && Path::new(file).file_name().is_some_and(|n| n == file)
}

/// Writes it whole beside the old file and moves it over, so a crash half way leaves the old one.
fn write(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().context("a file without a folder")?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The index line of a note.
fn line(note: &Note) -> String {
    let what = note
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if what.is_empty() {
        format!("- [{}]({})", note.name, note.file)
    } else {
        format!("- [{}]({}) — {what}", note.name, note.file)
    }
}

/// Whether an index line points at `file`.
fn points_at(l: &str, file: &str) -> bool {
    l.contains(&format!("]({file})"))
}

/// Saves a note in `dir`, as `file` or a file named after it, and puts its line in the index in place of the one
/// before. Gives the note as saved.
pub fn save(
    dir: &Path,
    file: Option<&str>,
    name: &str,
    description: &str,
    kind: &str,
    body: &str,
) -> Result<Note> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a note needs a name");
    }
    if !TYPES.contains(&kind) {
        bail!("a note's type is one of: {}", TYPES.join(", "));
    }
    let file = match file {
        Some(f) if plain_file(f) => f.to_string(),
        Some(f) => bail!("`{f}` is not a note's file name"),
        None => {
            // A new note does not take the place of another of the same file name.
            let base = file_for(name);
            let stem = base.trim_end_matches(".md").to_string();
            let mut f = base;
            let mut n = 2;
            while dir.join(&f).exists() {
                f = format!("{stem}-{n}.md");
                n += 1;
            }
            f
        }
    };
    let note = Note {
        file,
        name: name.to_string(),
        description: description.trim().to_string(),
        kind: kind.to_string(),
        body: body.trim().to_string(),
    };
    let front = serde_yaml::to_string(&Front {
        name: note.name.clone(),
        description: note.description.clone(),
        kind: note.kind.clone(),
    })?;
    write(
        &dir.join(&note.file),
        &format!("---\n{}---\n\n{}\n", front, note.body),
    )?;
    let index = std::fs::read_to_string(dir.join(INDEX)).unwrap_or_default();
    let mut lines: Vec<String> = index.lines().map(str::to_string).collect();
    match lines.iter().position(|l| points_at(l, &note.file)) {
        Some(n) => {
            if let Some(l) = lines.get_mut(n) {
                *l = line(&note);
            }
        }
        None => lines.push(line(&note)),
    }
    write(&dir.join(INDEX), &(lines.join("\n") + "\n"))?;
    Ok(note)
}

/// Deletes a note of `dir` and its line in the index.
pub fn remove(dir: &Path, file: &str) -> Result<()> {
    if !plain_file(file) {
        bail!("`{file}` is not a note's file name");
    }
    match std::fs::remove_file(dir.join(file)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    if let Ok(index) = std::fs::read_to_string(dir.join(INDEX)) {
        let kept: Vec<&str> = index.lines().filter(|l| !points_at(l, file)).collect();
        let text = if kept.is_empty() {
            String::new()
        } else {
            kept.join("\n") + "\n"
        };
        write(&dir.join(INDEX), &text)?;
    }
    Ok(())
}

fn index_text(dir: &Path) -> String {
    let text = std::fs::read_to_string(dir.join(INDEX)).unwrap_or_default();
    let text = text.trim();
    if text.len() <= MAX_INDEX_BYTES {
        return text.to_string();
    }
    let mut end = MAX_INDEX_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[… the rest of {} is not shown; read it when you need it]",
        &text[..end],
        dir.join(INDEX).display()
    )
}

/// What a note is, when to save and read one; `keep` says how notes are written and removed.
fn guidance(keep: &str) -> String {
    format!(
        "You keep a memory across sessions as Markdown notes: one folder for everything and one for this \
         project. A note is a file with front matter (`name`, `description`, `type`: user, feedback, project or \
         reference) and the fact as its body; for feedback and project notes, say why and how to apply it. Each \
         folder's {INDEX} lists its notes, one line each: `- [name](file.md) — description`. Save a note when the \
         user asks you to remember something, or tells you something worth knowing in later sessions: who they \
         are, how they want you to work, a decision about the project, where something is kept. {keep} Do not \
         save what the code, the git history or the instruction files already say. Read a note when its line is \
         relevant to the task. What the user says in this session comes before a note that disagrees."
    )
}

/// Both folders' indexes, each in a `memory_index` element; nothing for an empty one.
pub(crate) fn indexes(home: &Path, cwd: &Path) -> String {
    let mut p = String::new();
    for (scope, d) in [
        ("global", dir(home, cwd, Scope::Global)),
        ("project", dir(home, cwd, Scope::Project)),
    ] {
        let text = index_text(&d);
        if !text.is_empty() {
            p.push_str(&format!(
                "\n<memory_index scope=\"{scope}\">\n{text}\n</memory_index>\n"
            ));
        }
    }
    p
}

/// Shared by every agent the user runs through Codezal, said to another agent.
const SHARED: &str =
    "This memory is shared by every agent the user runs through Codezal. Keep notes here and \
     nowhere else: not in a memory of your own, which the other agents never read.";

/// The system prompt's part on memory: how to keep it, where it is, and both indexes.
pub fn prompt_section(home: &Path, cwd: &Path) -> String {
    format!(
        "\n# Memory\n{}\nGlobal memory: {}\nProject memory: {}\n{}",
        guidance(&format!(
            "Write the note and add its line to {INDEX}; update a note rather than adding another on the same \
             thing, and delete one that turned out wrong."
        )),
        dir(home, cwd, Scope::Global).display(),
        dir(home, cwd, Scope::Project).display(),
        indexes(home, cwd)
    )
}

/// The instructions of the memory's MCP server ([`crate::memory_mcp`]): the same notes, kept with its tools.
pub fn tools_section(home: &Path, cwd: &Path) -> String {
    format!(
        "# Memory\n{}\n{SHARED}\n{}",
        guidance(
            "Save a note with memory_save, giving `file` to change a note rather than adding another on the same \
             thing; delete one that turned out wrong with memory_remove. The index lines are kept for you."
        ),
        indexes(home, cwd)
    )
}

/// The memory part of another ACP agent's system prompt (Claude Code, Codex and the like), which a front end
/// hands it when a session opens: the same notes, so whichever agent a chat runs on reads and keeps one memory.
pub fn shared_section(home: &Path, cwd: &Path) -> String {
    format!("{}\n{SHARED}\n", prompt_section(home, cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_s_worktree_keeps_its_project_s_memory() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().canonicalize().unwrap().join("p");
        let wt = p.join(".codezal/worktrees/abc");
        std::fs::create_dir_all(p.join(".git")).unwrap();
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: elsewhere\n").unwrap();
        let home = tmp.path().join("home");
        assert_eq!(
            dir(&home, &wt.join("src"), Scope::Project),
            dir(&home, &p, Scope::Project)
        );
    }

    #[test]
    fn a_note_is_saved_with_its_index_line_changed_in_place_and_removed_with_it() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("global");
        let a = save(
            &d,
            None,
            "Works on: main",
            "commit to main: no branches",
            "feedback",
            "Why: x",
        )
        .unwrap();
        assert_eq!(a.file, "works-on-main.md");
        let b = save(&d, None, "Works on: main", "", "user", "again").unwrap();
        assert_eq!(b.file, "works-on-main-2.md");
        save(
            &d,
            Some(&a.file),
            "Works on: main",
            "changed\nover lines",
            "feedback",
            "Why: y",
        )
        .unwrap();
        let index = std::fs::read_to_string(d.join(INDEX)).unwrap();
        assert_eq!(
            index,
            "- [Works on: main](works-on-main.md) — changed over lines\n- [Works on: main](works-on-main-2.md)\n"
        );
        // A note written by hand, without a line in the index, is listed too.
        std::fs::write(d.join("hand.md"), "no front matter").unwrap();
        let all = notes(&d);
        assert_eq!(all.len(), 3);
        let first = all.iter().find(|n| n.file == "works-on-main.md").unwrap();
        assert_eq!(
            (
                first.description.as_str(),
                first.kind.as_str(),
                first.body.as_str()
            ),
            ("changed\nover lines", "feedback", "Why: y")
        );
        assert_eq!(
            all.iter().find(|n| n.file == "hand.md").unwrap().name,
            "hand"
        );
        remove(&d, "works-on-main.md").unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join(INDEX)).unwrap(),
            "- [Works on: main](works-on-main-2.md)\n"
        );
        assert!(!d.join("works-on-main.md").exists());
        remove(&d, "works-on-main-2.md").unwrap();
        assert_eq!(std::fs::read_to_string(d.join(INDEX)).unwrap(), "");
    }

    #[test]
    fn only_a_notes_own_file_is_written_or_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("m");
        for bad in ["../x.md", "a/b.md", INDEX, ".hidden.md", "x.txt", ".md"] {
            assert!(save(&d, Some(bad), "n", "", "user", "").is_err(), "{bad}");
            assert!(remove(&d, bad).is_err(), "{bad}");
        }
        assert!(save(&d, None, "n", "", "secret", "").is_err());
        assert!(save(&d, None, " ", "", "user", "").is_err());
    }

    #[test]
    fn the_prompt_holds_both_indexes_cut_short_and_names_the_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let cwd = tmp.path().join("proj");
        std::fs::create_dir_all(&cwd).unwrap();
        save(
            &dir(&home, &cwd, Scope::Global),
            None,
            "G",
            "global one",
            "user",
            "",
        )
        .unwrap();
        let p = prompt_section(&home, &cwd);
        assert!(p.contains(
            "<memory_index scope=\"global\">\n- [G](g.md) — global one\n</memory_index>"
        ));
        assert!(!p.contains("scope=\"project\""));
        let project = dir(&home, &cwd, Scope::Project);
        assert!(p.contains(&project.display().to_string()));
        assert!(project.starts_with(home.join("memory/projects")));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(INDEX), "x".repeat(MAX_INDEX_BYTES + 10)).unwrap();
        assert!(prompt_section(&home, &cwd).contains("the rest of"));
    }

    #[test]
    fn another_agent_gets_the_same_notes_and_is_told_to_keep_no_memory_of_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let cwd = tmp.path().join("proj");
        std::fs::create_dir_all(&cwd).unwrap();
        save(
            &dir(&home, &cwd, Scope::Global),
            None,
            "G",
            "global one",
            "user",
            "",
        )
        .unwrap();
        let shared = shared_section(&home, &cwd);
        assert!(shared.starts_with(&prompt_section(&home, &cwd)));
        assert!(shared.contains("not in a memory of your own"));
    }
}
