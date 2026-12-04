//! Which paths lie outside the folder a session works in, for the asking mode.
//!
//! What a tool reads goes to the model provider, so in the asking mode reading outside the working folder (or the
//! repository it is in) is asked about too, like writing and running commands already are: `~/.ssh`, another
//! project, `/etc`. "Always" then allows the repository the path is in, or its folder when it is in none.
//! Codezal's own places count as inside: the skill folders, whose files the model reads, and the folder where
//! long command output is saved for it.
//! Paths are compared after following symbolic links and removing `..`, so neither can hide where a path leads.

use std::path::{Component, Path, PathBuf};

/// The folders a session may read without asking.
#[derive(Debug, Clone)]
pub struct Folders {
    inside: Vec<PathBuf>,
}

impl Folders {
    /// The working folder, the repository it is in, the skill folders and the saved-output folder.
    pub fn new(cwd: &Path, codezal_home: &Path) -> Folders {
        let cwd = real(cwd);
        let mut inside = vec![cwd.clone()];
        if let Some(root) = repository(&cwd) {
            inside.push(root);
        }
        let user_home = crate::prompt::user_home();
        for dir in crate::prompt::skill_dirs(&cwd, codezal_home, user_home.as_deref()) {
            inside.push(real(&dir));
        }
        inside.push(real(&codezal_exec::spill_dir()));
        Folders { inside }
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.inside.iter().any(|d| path.starts_with(d))
    }
}

/// The folder "always" allows for a path outside: the repository it is in, or its own folder (the path itself when
/// it is a folder). `None` when that folder would be the home folder, the file system root or a folder above the
/// home folder: allowing `~` for `~/.zshrc` would allow `~/.ssh` too.
pub fn boundary(path: &Path) -> Option<PathBuf> {
    let dir = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map_or_else(|| path.to_path_buf(), Path::to_path_buf)
    };
    let folder = repository(&dir).unwrap_or(dir);
    let home = std::env::var_os("HOME").map(|h| real(Path::new(&h)));
    let too_wide =
        folder.parent().is_none() || home.as_ref().is_some_and(|h| h.starts_with(&folder));
    (!too_wide).then_some(folder)
}

/// The repository root above a folder; never the file system root or the home folder, which would cover
/// everything.
fn repository(dir: &Path) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(|h| real(Path::new(&h)));
    crate::prompt::git_root(dir).filter(|r| r.parent().is_some() && Some(r) != home.as_ref())
}

/// The path with `..` removed and symbolic links followed as far as it exists.
pub fn real(path: &Path) -> PathBuf {
    if let Ok(p) = path.canonicalize() {
        return p;
    }
    let lexical = lexical(path);
    let mut existing = lexical.as_path();
    let mut rest = Vec::new();
    while let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) {
        rest.push(name.to_owned());
        existing = parent;
        if let Ok(mut p) = existing.canonicalize() {
            p.extend(rest.iter().rev());
            return p;
        }
    }
    lexical
}

fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Where a shell command's arguments may reach outside the working folder: arguments that are absolute paths,
/// start at the home folder or climb with `..` (also as `--opt=value`). `unknown` is set when an argument names a
/// place through a variable, which cannot be known before the command runs.
#[derive(Debug, Default, PartialEq)]
pub struct Reach {
    pub paths: Vec<PathBuf>,
    pub unknown: bool,
}

pub fn command_reach(commands: &[Vec<String>], cwd: &Path) -> Reach {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut reach = Reach::default();
    for words in commands {
        // A path may also be the value of `--out=/x` or `of=/x`.
        let candidates = words.iter().skip(1).flat_map(|word| {
            let value = word.split_once('=').map(|(_, v)| v);
            std::iter::once(word.as_str()).chain(value)
        });
        for w in candidates {
            if names_variable(w) || (w.starts_with('~') && w != "~" && !w.starts_with("~/")) {
                reach.unknown = true;
                continue;
            }
            let path = if w == "~" || w.starts_with("~/") {
                match &home {
                    Some(h) => h.join(w.trim_start_matches('~').trim_start_matches('/')),
                    None => {
                        reach.unknown = true;
                        continue;
                    }
                }
            } else if w.starts_with('/') {
                PathBuf::from(w)
            } else if w == ".." || w.starts_with("../") || w.contains("/../") || w.ends_with("/..")
            {
                cwd.join(w)
            } else {
                continue;
            };
            reach.paths.push(real(&path));
        }
    }
    reach
}

/// `$HOME`, `${X}`, `$_x`: a variable, unlike the `$` that ends a pattern such as `'^a$'`.
fn names_variable(word: &str) -> bool {
    word.as_bytes()
        .windows(2)
        .any(|w| w[0] == b'$' && (w[1].is_ascii_alphabetic() || w[1] == b'_' || w[1] == b'{'))
}

/// A path for the user to read: the home folder shown as `~`.
pub fn display(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(|h| real(Path::new(&h))) {
        if let Ok(rest) = path.strip_prefix(&home) {
            return if rest.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", rest.display())
            };
        }
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(c: &str) -> Vec<Vec<String>> {
        codezal_tools::command::split(c).unwrap()
    }

    #[test]
    fn the_working_folder_and_its_repository_are_inside() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("app/src")).unwrap();
        std::fs::create_dir_all(tmp.path().join("other")).unwrap();
        let f = Folders::new(&repo.join("app"), &tmp.path().join("codezal-home"));
        assert!(f.contains(&real(&repo.join("app/src/main.rs"))));
        assert!(f.contains(&real(&repo.join("README.md"))));
        assert!(!f.contains(&real(&tmp.path().join("other/x"))));
        assert!(!f.contains(&real(&repo.join("app/../../other/x"))));
        // Codezal's own places: saved command output and skills.
        assert!(f.contains(&real(&codezal_exec::spill_dir().join("out-1.log"))));
        assert!(f.contains(&real(&tmp.path().join("codezal-home/skills/s/SKILL.md"))));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(tmp.path().join("other"), repo.join("app/link")).unwrap();
            assert!(!f.contains(&real(&repo.join("app/link/x"))));
        }
    }

    #[test]
    fn always_allows_the_repository_or_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("lib");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.rs"), "").unwrap();
        std::fs::create_dir_all(tmp.path().join("notes")).unwrap();
        assert_eq!(boundary(&real(&repo.join("src/a.rs"))), Some(real(&repo)));
        assert_eq!(
            boundary(&real(&tmp.path().join("notes/n.md"))),
            Some(real(&tmp.path().join("notes")))
        );
        assert_eq!(
            boundary(&real(&tmp.path().join("notes"))),
            Some(real(&tmp.path().join("notes")))
        );
        // Never the home folder, a folder above it, or the root.
        let home = real(Path::new(&std::env::var_os("HOME").unwrap()));
        assert_eq!(boundary(&home.join(".zshrc-codezal-test")), None);
        assert_eq!(boundary(&home), None);
        assert_eq!(boundary(Path::new("/")), None);
        assert_eq!(boundary(Path::new("/etc-codezal-test")), None);
    }

    #[test]
    fn commands_reach_paths_named_in_their_arguments() {
        let cwd = Path::new("/w/p");
        let r = command_reach(
            &words("cat /etc/hosts ../x src/a --out=/tmp/o -n 3 && grep 'a$' f"),
            cwd,
        );
        assert!(!r.unknown);
        assert_eq!(r.paths.len(), 3, "{:?}", r.paths);
        assert!(r.paths[1].ends_with("w/x"), "{:?}", r.paths);
        assert_eq!(
            command_reach(&words("dd if=x of=/etc/x"), cwd).paths.len(),
            1
        );
        assert!(command_reach(&words("cat $HOME/.ssh/id_rsa"), cwd).unknown);
        assert!(command_reach(&words("cat ${X}"), cwd).unknown);
        assert!(command_reach(&words("cat ~other/x"), cwd).unknown);
        let home = command_reach(&words("cat ~/.ssh/config"), cwd);
        assert_eq!(home.paths.len(), 1);
        assert!(home.paths[0].ends_with(".ssh/config"));
        assert_eq!(
            command_reach(&words("git push origin main"), cwd),
            Reach::default()
        );
    }
}
