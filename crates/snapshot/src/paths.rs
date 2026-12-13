//! Paths as the store finds a repository by them: one repository always gets the same store, whoever asks.

use std::path::{Component, Path, PathBuf};

/// The path with `..` removed and symbolic links followed as far as it exists.
pub fn real(path: &Path) -> PathBuf {
    without_verbatim(resolved(path))
}

fn resolved(path: &Path) -> PathBuf {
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

/// `C:\x` for the `\\?\C:\x` that resolving gives on Windows. A name joined to a path with that prefix has its
/// `..` removed on the way, before a check can see that it climbs: `build/{a,../../..}` would come out as a
/// harmless name inside `build`.
fn without_verbatim(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        if let Some(rest) = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
            if rest.as_bytes().get(1) == Some(&b':') {
                return PathBuf::from(rest);
            }
        }
    }
    path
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

/// The repository folder `dir` is in: the nearest folder holding `.git`.
pub(crate) fn git_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}
