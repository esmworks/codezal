//! What the sidebar keeps between runs and the agent has no place for: the order of the project folders and the
//! ones added by hand, the pinned chats, the folded groups and the column's width, and whether it is put away. It lives beside codezal's own
//! files, in `desktop.json` of codezal's home, so an isolated home isolates it too. Which chats are archived is the
//! agent's to keep, so the terminal UI and the window agree on it; `archived` holds what the agent's list says.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Saved {
    /// Project folders in the order the list shows them; a folder added by hand is here before its first chat.
    pub folders: Vec<String>,
    pub pinned: Vec<String>,
    /// The archived chats as the agent last listed them.
    #[serde(skip)]
    pub archived: Vec<String>,
    /// Chats archived here before the agent kept the marks, kept under their old name until the agent lists each
    /// as archived, so a mark the agent did not take is offered again on the next start rather than lost.
    #[serde(rename = "archived", skip_serializing_if = "Vec::is_empty")]
    pub handover: Vec<String>,
    /// The groups folded shut, by key: a folder's path, or one of the section keys.
    pub closed: Vec<String>,
    /// The archive section shows its chats.
    pub archive_open: bool,
    pub width: Option<f32>,
    /// The column is put away, leaving the whole window to the chat.
    pub hidden: bool,
}

/// codezal's home: `CODEZAL_HOME`, else `.codezal` in the home folder, as codezal itself finds it.
pub fn home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("CODEZAL_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(h));
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".codezal"))
}

pub fn path() -> Option<PathBuf> {
    home().map(|h| h.join("desktop.json"))
}

impl Saved {
    /// What was kept; nothing when there is no file or it cannot be read, so a damaged file costs the
    /// preferences, not the window.
    pub fn load(path: Option<&Path>) -> Saved {
        path.and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Writes it whole to a file beside the old one and moves it over, so a crash half way leaves the old one.
    pub fn store(&self, path: Option<&Path>) -> std::io::Result<()> {
        let Some(path) = path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.pinned.iter().any(|p| p == id)
    }

    pub fn is_archived(&self, id: &str) -> bool {
        self.archived.iter().any(|p| p == id)
    }

    pub fn is_closed(&self, key: &str) -> bool {
        self.closed.iter().any(|k| k == key)
    }

    pub fn set_pinned(&mut self, id: &str, on: bool) {
        toggle(&mut self.pinned, id, on);
    }

    /// An archived chat leaves the pinned ones; one taken back out goes to its project.
    pub fn set_archived(&mut self, id: &str, on: bool) {
        toggle(&mut self.archived, id, on);
        if on {
            toggle(&mut self.pinned, id, false);
        }
    }

    pub fn set_closed(&mut self, key: &str, on: bool) {
        toggle(&mut self.closed, key, on);
    }

    /// A folder added by hand goes to the top of the list.
    pub fn add_folder(&mut self, path: &str) {
        self.folders.retain(|f| f != path);
        self.folders.insert(0, path.to_owned());
    }

    /// Forgets the ids of chats the agent no longer lists. Only a list that came in and holds something is
    /// trusted: an agent that failed to start lists nothing, and that must not cost every pin.
    pub fn prune(&mut self, listed: &[&str]) -> bool {
        if listed.is_empty() {
            return false;
        }
        let before = (self.pinned.len(), self.handover.len());
        self.pinned.retain(|id| listed.contains(&id.as_str()));
        self.archived.retain(|id| listed.contains(&id.as_str()));
        self.handover.retain(|id| listed.contains(&id.as_str()));
        before != (self.pinned.len(), self.handover.len())
    }
}

fn toggle(list: &mut Vec<String>, id: &str, on: bool) {
    let has = list.iter().any(|x| x == id);
    if on && !has {
        list.push(id.to_owned());
    } else if !on && has {
        list.retain(|x| x != id);
    }
}

#[cfg(test)]
mod tests {
    use super::Saved;

    #[test]
    fn what_is_kept_comes_back_and_a_damaged_file_gives_the_defaults() {
        let dir = std::env::temp_dir().join(format!("czd-saved-{}", std::process::id()));
        let path = dir.join("desktop.json");
        let mut s = Saved::default();
        s.add_folder("/p/app");
        s.set_pinned("a", true);
        s.width = Some(300.0);
        s.store(Some(&path)).unwrap();
        assert_eq!(Saved::load(Some(&path)), s);
        // Archive marks are the agent's: an older file's are read to be handed over, and kept until they are.
        std::fs::write(&path, r#"{"archived":["x"]}"#).unwrap();
        let mut old = Saved::load(Some(&path));
        assert_eq!(
            (old.handover.as_slice(), old.archived.len()),
            (&["x".to_string()][..], 0)
        );
        old.store(Some(&path)).unwrap();
        assert_eq!(Saved::load(Some(&path)).handover, ["x"]);
        old.handover.clear();
        old.store(Some(&path)).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("archived"));
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Saved::load(Some(&path)), Saved::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn archiving_unpins_and_an_empty_list_prunes_nothing() {
        let mut s = Saved::default();
        s.set_pinned("a", true);
        s.set_pinned("b", true);
        s.set_archived("a", true);
        assert_eq!(s.pinned, ["b"]);
        assert!(!s.prune(&[]));
        assert_eq!(s.pinned, ["b"]);
        assert!(s.prune(&["a"]));
        assert!(s.pinned.is_empty());
        assert_eq!(s.archived, ["a"]);
    }

    #[test]
    fn an_added_folder_goes_first_once() {
        let mut s = Saved::default();
        s.add_folder("/a");
        s.add_folder("/b");
        s.add_folder("/a");
        assert_eq!(s.folders, ["/a", "/b"]);
    }
}
