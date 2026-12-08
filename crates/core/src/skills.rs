//! Skills turned off: kept by name in `<home>/skills.json` (`{"off": [...]}`), so a skill can stay on disk without
//! being offered. One turned off is left out of the system prompt and of the `/skill:` commands, and does not run.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default)]
struct File {
    #[serde(default)]
    off: BTreeSet<String>,
}

fn path(home: &Path) -> PathBuf {
    home.join("skills.json")
}

/// The names of the skills turned off; none when the file is missing or cannot be read.
pub fn off(home: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path(home))
        .ok()
        .and_then(|t| serde_json::from_str::<File>(&t).ok())
        .map(|f| f.off)
        .unwrap_or_default()
}

/// Turns a skill on or off, by name.
pub fn set(home: &Path, name: &str, on: bool) -> Result<()> {
    let mut f = File { off: off(home) };
    if on {
        f.off.remove(name);
    } else {
        f.off.insert(name.to_string());
    }
    std::fs::create_dir_all(home)?;
    let tmp = home.join(".skills.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&f)?)?;
    std::fs::rename(&tmp, path(home))?;
    Ok(())
}

/// Where a skill comes from: `project` for the folders of the working folder's repository, `codezal` for
/// `<home>/skills`, `user` for the person's other skill folders.
pub fn scope(skill: &Path, cwd: &Path, home: &Path) -> &'static str {
    if crate::prompt::agents_dirs(cwd)
        .iter()
        .any(|d| skill.starts_with(d.join(".agents")) || skill.starts_with(d.join(".claude")))
    {
        "project"
    } else if skill.starts_with(home.join("skills")) {
        "codezal"
    } else {
        "user"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_turned_off_is_kept_by_name_until_turned_on() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        assert!(off(home).is_empty());
        set(home, "deploy", false).unwrap();
        set(home, "lint", false).unwrap();
        set(home, "lint", true).unwrap();
        assert_eq!(off(home).into_iter().collect::<Vec<_>>(), ["deploy"]);
        std::fs::write(home.join("skills.json"), "not json").unwrap();
        assert!(off(home).is_empty());
    }

    #[test]
    fn a_skill_says_whether_it_is_the_projects_codezals_or_the_users() {
        let tmp = tempfile::tempdir().unwrap();
        let (cwd, home) = (tmp.path().join("p"), tmp.path().join("h"));
        let skill = |d: &Path| d.join("x/SKILL.md");
        assert_eq!(
            scope(&skill(&cwd.join(".claude/skills")), &cwd, &home),
            "project"
        );
        assert_eq!(scope(&skill(&home.join("skills")), &cwd, &home), "codezal");
        assert_eq!(
            scope(&skill(&tmp.path().join("u/.agents/skills")), &cwd, &home),
            "user"
        );
    }
}
