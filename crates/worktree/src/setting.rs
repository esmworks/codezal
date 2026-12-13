//! Whether a new chat gets a worktree of its own, set once for every Codezal front end: the desktop app, the TUI
//! and the command line read the same `worktrees.json` in Codezal's folder. Keys this version does not know are
//! kept when it writes the file.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// When a new chat in a git repository works in a worktree of its own.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Every new chat does.
    #[default]
    Always,
    /// Each new chat says: the desktop app's composer has a box for it, the TUI `/worktree on`.
    Ask,
    /// None does: chats work in the project's own folder.
    Never,
}

impl Use {
    pub const ALL: [Use; 3] = [Use::Always, Use::Ask, Use::Never];

    pub fn as_str(self) -> &'static str {
        match self {
            Use::Always => "always",
            Use::Ask => "ask",
            Use::Never => "never",
        }
    }

    pub fn parse(s: &str) -> Option<Use> {
        Use::ALL.into_iter().find(|u| u.as_str() == s)
    }

    /// The setting kept in Codezal's folder `home`; always when it is missing or cannot be read.
    pub fn load(home: &Path) -> Use {
        read(&file(home))
            .get("use")
            .and_then(Value::as_str)
            .and_then(Use::parse)
            .unwrap_or_default()
    }

    /// Keeps the setting in Codezal's folder `home`. Written to a file of this process's own and renamed over the
    /// old one, so a reader never sees half of it.
    pub fn save(self, home: &Path) -> std::io::Result<()> {
        let path = file(home);
        let mut object = read(&path);
        object.insert("use".into(), Value::String(self.as_str().into()));
        let text = serde_json::to_string_pretty(&Value::Object(object))?;
        std::fs::create_dir_all(home)?;
        let tmp = path.with_extension(format!("json.{}", std::process::id()));
        std::fs::write(&tmp, text + "\n")?;
        std::fs::rename(&tmp, &path)
    }
}

fn file(home: &Path) -> PathBuf {
    home.join("worktrees.json")
}

fn read(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| match v {
            Value::Object(o) => Some(o),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_means_always() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(Use::load(home.path()), Use::Always);
    }

    #[test]
    fn the_setting_is_kept_with_what_else_the_file_holds() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("worktrees.json"), r#"{"other": 1}"#).unwrap();
        Use::Ask.save(home.path()).unwrap();
        assert_eq!(Use::load(home.path()), Use::Ask);
        let text = std::fs::read_to_string(home.path().join("worktrees.json")).unwrap();
        assert!(text.contains("\"other\": 1"), "{text}");
    }

    #[test]
    fn a_value_this_version_does_not_know_means_always() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("worktrees.json"),
            r#"{"use": "sometimes"}"#,
        )
        .unwrap();
        assert_eq!(Use::load(home.path()), Use::Always);
    }
}
