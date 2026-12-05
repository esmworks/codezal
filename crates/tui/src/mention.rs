//! `@` in the input names a file or folder of the working folder: while an `@` word is typed, the files that match
//! it are listed above the input, and choosing one puts its path there. The message is sent with the path as it
//! stands; the model reads the file with its own tools when it needs it, so a large file or a folder does not fill
//! the context.

use std::path::Path;

use crate::slash::{score, Item};

/// The files and folders listed at most, so a home folder or a huge tree does not hold the input up.
pub const MOST: usize = 20_000;
/// The matches offered at most.
const OFFERED: usize = 50;

/// The `@` word the cursor is in or at the end of: where its `@` is, in bytes, and what follows it up to the
/// cursor. The `@` starts the input or follows a space, so an address such as `me@example.com` is not one.
pub fn token(input: &str, cursor: usize) -> Option<(usize, &str)> {
    let before = &input[..cursor];
    let start = before.rfind(char::is_whitespace).map_or(0, |i| {
        i + before[i..].chars().next().map_or(1, char::len_utf8)
    });
    let word = &before[start..];
    let query = word.strip_prefix('@')?;
    if query.starts_with('"') {
        return None;
    }
    Some((start, query))
}

/// Where the `@` word at `start` ends: at the next space or the end of the input.
pub fn word_end(input: &str, start: usize) -> usize {
    input[start..]
        .find(char::is_whitespace)
        .map_or(input.len(), |i| start + i)
}

/// The files and folders under `root`, as paths relative to it with `/` between names and a `/` after a folder.
/// What `.gitignore` and the like leave out is left out here too, `.git` with it; hidden files are kept.
pub fn list(root: &Path) -> Vec<String> {
    let walk = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    let mut out = Vec::new();
    for entry in walk.flatten() {
        if out.len() >= MOST {
            break;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let mut path = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if entry.file_type().is_some_and(|t| t.is_dir()) {
            path.push('/');
        }
        out.push(path);
    }
    out
}

/// The paths that match `query`, best first. A match in the file's own name beats one in the folders above it,
/// and among equal matches the shallower and shorter path comes first. With nothing typed, the top of the tree.
pub fn matches(query: &str, files: &[String]) -> Vec<Item> {
    let query = query.to_lowercase();
    let mut scored: Vec<(u32, usize, usize, &String)> = files
        .iter()
        .filter_map(|path| {
            let lower = path.to_lowercase();
            let name = lower
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default();
            let s = if query.is_empty() {
                0
            } else {
                // A query with a `/` is about the whole path; one without, mostly about the name.
                let in_name = (!query.contains('/'))
                    .then(|| score(&query, name))
                    .flatten();
                let in_path = score(&query, &lower).map(|s| s + 10_000);
                in_name.into_iter().chain(in_path).min()?
            };
            Some((
                s,
                path.trim_end_matches('/').matches('/').count(),
                path.len(),
                path,
            ))
        })
        .collect();
    scored.sort();
    scored
        .into_iter()
        .take(OFFERED)
        .map(|(_, _, _, path)| Item {
            sigil: '@',
            name: path.clone(),
            args: None,
            needs_args: false,
            description: String::new(),
        })
        .collect()
}

/// What goes in the input for `path`: `@path`, in quotes when it holds a space, and a space after a file so the
/// next word can be typed. A folder is left open for a name in it.
pub fn insertion(path: &str) -> String {
    let folder = path.ends_with('/');
    let mut out = if path.contains(char::is_whitespace) {
        format!("@\"{path}\"")
    } else {
        format!("@{path}")
    };
    if !folder || out.ends_with('"') {
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(query: &str, files: &[&str]) -> Vec<String> {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        matches(query, &files).into_iter().map(|i| i.name).collect()
    }

    #[test]
    fn an_at_word_is_found_up_to_the_cursor() {
        assert_eq!(token("@", 1), Some((0, "")));
        assert_eq!(token("look at @src/ma", 15), Some((8, "src/ma")));
        assert_eq!(token("look at @src/ma", 10), Some((8, "s")));
        assert_eq!(token("mail me@example.com", 19), None);
        assert_eq!(token("@a b", 4), None, "the word ended");
        assert_eq!(token("x\n@ab", 5), Some((2, "ab")));
        assert_eq!(token("@\"my f", 6), None, "a quoted path is done");
        assert_eq!(word_end("see @src/ma and", 4), 11);
        assert_eq!(word_end("see @src", 4), 8);
    }

    #[test]
    fn the_name_matters_more_than_the_folders_above_it() {
        let files = [
            "app/main.rs",
            "main/",
            "main/lib.rs",
            "src/domain.rs",
            "README.md",
        ];
        assert_eq!(
            names("main", &files),
            ["main/", "app/main.rs", "src/domain.rs", "main/lib.rs"]
        );
        assert_eq!(names("readme", &files), ["README.md"]);
        assert_eq!(names("main/l", &files), ["main/lib.rs"]);
        assert!(names("zzz", &files).is_empty());
        // Nothing typed: the shallowest first.
        assert_eq!(names("", &files)[..2], ["main/", "README.md"]);
    }

    #[test]
    fn a_path_goes_in_quoted_when_it_has_a_space_and_a_folder_stays_open() {
        assert_eq!(insertion("src/main.rs"), "@src/main.rs ");
        assert_eq!(insertion("src/"), "@src/");
        assert_eq!(insertion("my docs/a b.md"), "@\"my docs/a b.md\" ");
        assert_eq!(insertion("my docs/"), "@\"my docs/\" ");
    }

    #[test]
    fn ignored_files_and_git_are_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "x").unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        std::fs::write(root.join("target/out"), "").unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(root.join(".env.example"), "").unwrap();
        let mut all = list(root);
        all.sort();
        assert_eq!(all, [".env.example", ".gitignore", "src/", "src/main.rs"]);
    }
}
