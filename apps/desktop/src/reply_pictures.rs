//! Pictures in the agent's replies. A reply that writes `![what it shows](shot.png)` shows the file in the
//! timeline, so the agent can show the person a screenshot it took of the work instead of describing it.
//!
//! Files are read only from the chat's folder and the machine's temporary folders: an agent writes a screenshot
//! it takes into a temporary folder so as not to leave it among the project's files. A picture elsewhere shows its
//! words, as does one too large to show.
//!
//! Nothing is fetched from the web. An address in a reply may come from a page or a file the model read, and
//! fetching it would hand whatever the address carries to that host; a link's favicon would tell a favicon service
//! every host the chat links to. So a web picture shows its words, and a link its plain mark.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use session_view::images::markdown::{FileFetch, WebFetch};

use crate::host::Host;

/// Largest picture read for a reply: more than a screenshot of a large screen, less than the timeline keeps.
const MOST_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Default)]
pub struct State {
    /// The folder the reader was last given, so a chat opened in another folder gives it anew.
    folder: Option<String>,
}

/// Gives the timeline its reader for the chat's folder when that changes. Giving it again also tries the pictures
/// that failed before, as a file may have been written since.
pub fn tick(s: &mut Host) -> bool {
    if s.reply_pictures.folder.as_deref() == Some(s.cwd.as_str()) {
        return false;
    }
    s.reply_pictures.folder = Some(s.cwd.clone());
    let roots = roots(&s.cwd);
    let files: FileFetch = Arc::new(move |directory, path| read(&roots, directory, path));
    let web: WebFetch = Arc::new(|_| Err("pictures from the web are not shown".into()));
    s.view.media.markdown.set_fetch(files, web);
    true
}

/// The folders pictures are read from, each as the file system names it, so a link into one is followed before
/// it is compared.
fn roots(cwd: &str) -> Vec<PathBuf> {
    let mut roots = vec![std::env::temp_dir()];
    if !cwd.is_empty() {
        roots.push(PathBuf::from(cwd));
    }
    #[cfg(unix)]
    roots.push(PathBuf::from("/tmp"));
    roots.iter().filter_map(|r| r.canonicalize().ok()).collect()
}

/// The bytes of picture `path` in `directory`, a relative path being read from the chat's folder.
fn read(roots: &[PathBuf], directory: &str, path: &str) -> Result<Vec<u8>, String> {
    let real = Path::new(directory)
        .join(path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !roots.iter().any(|r| real.starts_with(r)) {
        return Err("only pictures in the chat's folder or a temporary folder are shown".into());
    }
    let meta = std::fs::metadata(&real).map_err(|e| e.to_string())?;
    // A pipe or a device named like a picture would hold the reader for good.
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > MOST_BYTES {
        return Err(format!("larger than {} MB", MOST_BYTES / 1024 / 1024));
    }
    std::fs::read(&real).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "codezal-reply-pictures-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn a_picture_in_the_chats_folder_is_read_by_its_relative_path() {
        let dir = folder("relative");
        std::fs::create_dir_all(dir.join("shots")).unwrap();
        std::fs::write(dir.join("shots/a.png"), b"png").unwrap();
        let roots = vec![dir.clone()];
        assert_eq!(
            read(&roots, dir.to_str().unwrap(), "shots/a.png").unwrap(),
            b"png"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_outside_the_folders_is_not_read() {
        let dir = folder("outside");
        let project = dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(dir.join("secret.png"), b"png").unwrap();
        let roots = vec![project.clone()];
        // Climbing out of the folder, and naming the file outright, both fail.
        assert!(read(&roots, project.to_str().unwrap(), "../secret.png").is_err());
        assert!(read(&roots, dir.to_str().unwrap(), "secret.png").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_not_followed() {
        let dir = folder("link");
        let project = dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(dir.join("secret.png"), b"png").unwrap();
        std::os::unix::fs::symlink(dir.join("secret.png"), project.join("shot.png")).unwrap();
        let roots = vec![project.clone()];
        assert!(read(&roots, project.to_str().unwrap(), "shot.png").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_named_like_a_picture_is_not_read() {
        let dir = folder("folder");
        std::fs::create_dir_all(dir.join("x.png")).unwrap();
        let roots = vec![dir.clone()];
        assert!(read(&roots, dir.to_str().unwrap(), "x.png").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_temporary_folder_is_always_a_root() {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        assert!(roots("").contains(&temp));
    }
}
