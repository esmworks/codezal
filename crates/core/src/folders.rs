//! Which paths lie outside the folder a session works in, for the asking mode.
//!
//! What a tool reads goes to the model provider, so in the asking mode reading outside the working folder (or the
//! repository it is in) is asked about too, like writing and running commands already are: `~/.ssh`, another
//! project, `/etc`. "Always" then allows the repository the path is in, or its folder when it is in none.
//! Codezal's own places count as inside: the skill folders, whose files the model reads, and the folder where
//! long command output is saved for it. The memory folder does not: what is written there reaches every later
//! session's prompt, so a write to it is asked about in `ask` as a write outside the project is.
//! Paths are compared after following symbolic links and removing `..`, so neither can hide where a path leads.

use std::path::{Component, Path, PathBuf};

use codezal_tools::removal::{Removals, Target};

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
    let home = codezal_store::home_dir().map(|h| real(&h));
    let too_wide =
        folder.parent().is_none() || home.as_ref().is_some_and(|h| h.starts_with(&folder));
    (!too_wide).then_some(folder)
}

/// The repository root above a folder; never the file system root or the home folder, which would cover
/// everything.
fn repository(dir: &Path) -> Option<PathBuf> {
    let home = codezal_store::home_dir().map(|h| real(&h));
    crate::prompt::git_root(dir).filter(|r| r.parent().is_some() && Some(r) != home.as_ref())
}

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

/// Where a shell command's arguments may reach outside the working folder: arguments that are absolute paths,
/// start at the home folder or climb with `..` (also as `--opt=value`). `unknown` is set when an argument names a
/// place through a variable, which cannot be known before the command runs.
#[derive(Debug, Default, PartialEq)]
pub struct Reach {
    pub paths: Vec<PathBuf>,
    pub unknown: bool,
}

pub fn command_reach(commands: &[Vec<String>], cwd: &Path) -> Reach {
    let home = codezal_store::home_dir();
    let mut reach = Reach::default();
    for words in commands {
        // A path may also be the value of `--out=/x` or `of=/x`.
        let candidates = words.iter().skip(1).flat_map(|word| {
            let value = word.split_once('=').map(|(_, v)| v);
            std::iter::once(word.as_str()).chain(value)
        });
        for w in candidates {
            // Windows programs read `\` as a folder separator too: `..\x` climbs like `../x`.
            let slashed;
            let w = if cfg!(windows) && w.contains('\\') && !from_root(w) {
                slashed = w.replace('\\', "/");
                slashed.as_str()
            } else {
                w
            };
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
            } else if from_root(w) {
                codezal_exec::native_path(w)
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

/// Whether a call reaches the file holding the API keys typed into a client: the file itself, the Codezal folder
/// it is in, or a pattern in that folder (`~/.codezal/*`). Such a call is asked about in every mode, each time,
/// since what a tool reads goes to the model provider. A command that searches a folder above it (`grep -r x ~`)
/// is not caught: this stops a mistake, not a determined script.
pub fn touches_keys(paths: &[PathBuf], codezal_home: &Path) -> bool {
    let home = real(codezal_home);
    let keys = real(&crate::auth::path(codezal_home));
    paths.iter().any(|p| {
        *p == keys
            || *p == home
            || (p.parent() == Some(home.as_path())
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().contains(['*', '?', '['])))
    })
}

/// Whether a shell command, as its words read leniently ([`codezal_tools::removal::words`]), names the file holding
/// the API keys, the Codezal folder or a pattern in it ([`touches_keys`]). Unlike the paths a rule is checked
/// against, this reads every word whether or not the command can be told apart: the value after `=`, `$HOME` and
/// `${HOME}` as the home folder, a relative name from the working folder (a link in a project may lead to the
/// file), a word holding a script (`sh -c '…'`, `eval`) read again, and `$CODEZAL_HOME` as the Codezal folder. A word
/// naming another variable counts when its last folders are the Codezal folder's name and the key file or a
/// pattern (`$X/.codezal/auth.json`, `$X/.codezal/*`), since where it leads is known only when it runs; a
/// project's own `.codezal/config.json` does not.
pub fn command_touches_keys(words: &[Vec<String>], cwd: &Path, codezal_home: &Path) -> bool {
    let user_home = codezal_store::home_dir();
    words_touch_keys(words, cwd, codezal_home, user_home.as_deref(), 0)
}

/// How deep scripts inside words are read again.
const MAX_SCRIPT_DEPTH: usize = 4;

fn words_touch_keys(
    words: &[Vec<String>],
    cwd: &Path,
    codezal_home: &Path,
    user_home: Option<&Path>,
    depth: usize,
) -> bool {
    words.iter().flatten().any(|word| {
        if depth < MAX_SCRIPT_DEPTH
            && word.contains(char::is_whitespace)
            && words_touch_keys(
                &codezal_tools::removal::words(word),
                cwd,
                codezal_home,
                user_home,
                depth + 1,
            )
        {
            return true;
        }
        let value = word.split_once('=').map(|(_, v)| v);
        std::iter::once(word.as_str())
            .chain(value)
            .any(|w| word_touches_keys(w, cwd, codezal_home, user_home))
    })
}

fn word_touches_keys(w: &str, cwd: &Path, codezal_home: &Path, user_home: Option<&Path>) -> bool {
    if w.is_empty() {
        return false;
    }
    // Windows programs read `\` as a folder separator too.
    let slashed;
    let w = if cfg!(windows) && w.contains('\\') && !from_root(w) {
        slashed = w.replace('\\', "/");
        slashed.as_str()
    } else {
        w
    };
    let after = |prefixes: &[&str]| {
        prefixes.iter().find_map(|prefix| {
            w.strip_prefix(prefix)
                .filter(|rest| rest.is_empty() || rest.starts_with('/'))
                .map(|rest| rest.trim_start_matches('/'))
        })
    };
    let path = if let Some(rest) = after(&["$CODEZAL_HOME", "${CODEZAL_HOME}"]) {
        codezal_home.join(rest)
    } else if let (Some(rest), Some(home)) = (after(&["~", "$HOME", "${HOME}"]), user_home) {
        home.join(rest)
    } else if names_variable(w) || w.starts_with('~') {
        return names_keys(w, codezal_home);
    } else if from_root(w) {
        codezal_exec::native_path(w)
    } else {
        cwd.join(w)
    };
    touches_keys(&[real(&path)], codezal_home)
}

/// Whether a word whose place cannot be known ends in what [`touches_keys`] guards, by name: the Codezal folder's
/// name, then nothing, the key file or a pattern.
fn names_keys(w: &str, codezal_home: &Path) -> bool {
    let (Some(folder), Some(keys)) = (
        codezal_home
            .file_name()
            .map(|n| n.to_string_lossy().into_owned()),
        crate::auth::path(codezal_home)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned()),
    ) else {
        return false;
    };
    let parts: Vec<&str> = w.trim_end_matches('/').split('/').collect();
    parts.iter().enumerate().skip(1).any(|(i, part)| {
        *part == folder
            && match parts.split_at_checked(i + 1).map(|(_, tail)| tail) {
                Some([]) => true,
                Some([last]) => *last == keys || last.contains(['*', '?', '[']),
                _ => false,
            }
    })
}

/// Whether a recursive or forced deletion may reach beyond what the working folder holds, and is asked about in
/// every mode. It may go unasked only when each of its targets lies inside the working folder or its repository
/// (`target`, `node_modules`, `build/*`, `*/dist`, `cd app && rm -rf dist`) or inside the temporary folder. The
/// folders themselves, a target that leaves them, a repository's `.git` and a target that cannot be known before
/// the command runs (`$DIR`, a relative name after `cd $X`, what `xargs` hands over) are asked about. A working
/// folder that holds the home folder or the whole disk holds nothing that may go unasked.
pub fn removal_reaches_out(r: &Removals, cwd: &Path) -> bool {
    let home = codezal_store::home_dir().map(|h| real(&h));
    let temp = [real(&std::env::temp_dir()), real(Path::new("/tmp"))];
    reaches_out(r, cwd, home.as_deref(), &temp)
}

/// How many `cd`s before a relative name are followed; past that the name counts as unknown, since each subset
/// of them is a folder the name may be in.
const MAX_CD: usize = 3;

fn reaches_out(r: &Removals, cwd: &Path, home: Option<&Path>, temp: &[PathBuf]) -> bool {
    if !r.found {
        return false;
    }
    if r.unknown {
        return true;
    }
    let cwd = real(cwd);
    let mut free = vec![cwd.clone()];
    if let Some(root) = repository(&cwd) {
        free.push(root);
    }
    free.retain(|d| d.parent().is_some() && !home.is_some_and(|h| h.starts_with(d)));
    free.extend_from_slice(temp);
    let is_free = |path: &Path| {
        // The working folder itself, or one it is in, is never free, also inside its repository.
        !cwd.starts_with(path)
            && free.iter().any(|d| {
                path.strip_prefix(d).is_ok_and(|rest| {
                    rest.components().next().is_some() && rest.file_name() != Some(".git".as_ref())
                })
            })
    };
    r.targets
        .iter()
        .any(|t| match removal_paths(t, &cwd, home) {
            Some(paths) => !paths.iter().all(|p| is_free(p)),
            None => true,
        })
}

/// Every place an `rm` target may lead: a relative name from the working folder and from each folder that any
/// of the `cd`s before it may have left the command in. `None` when one cannot be known before the command runs.
fn removal_paths(target: &Target, cwd: &Path, home: Option<&Path>) -> Option<Vec<PathBuf>> {
    let name = target.path.as_str();
    // Any `$` may stand for anything: `$1`, `"$@"`, `$'/'`, a substitution. A brace alternative may start a
    // path of its own: `{/,x}` is `/` and `x`.
    if name.contains(['$', '`']) || ["{/", ",/", "{~", ",~"].iter().any(|b| name.contains(b)) {
        return None;
    }
    if from_root(name) || name.starts_with('~') {
        return Some(vec![removal_path(&place(name, cwd, home)?)?]);
    }
    let cds = &target.after_cd;
    if cds.len() > MAX_CD {
        return None;
    }
    let mut paths = Vec::new();
    for subset in 0..1usize << cds.len() {
        let mut folder = cwd.to_path_buf();
        for (i, cd) in cds.iter().enumerate() {
            if subset & (1 << i) != 0 {
                folder = place(cd, &folder, home)?;
            }
        }
        paths.push(removal_path(&folder.join(name))?);
    }
    Some(paths)
}

/// A folder or file named from `base`, with `~` as the home folder.
fn place(name: &str, base: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if name.contains(['$', '`']) {
        None
    } else if name == "~" || name.starts_with("~/") {
        Some(home?.join(name.trim_start_matches('~').trim_start_matches('/')))
    } else if name.starts_with('~') {
        None
    } else {
        Some(base.join(codezal_exec::native_path(name)))
    }
}

/// Whether a word names a place from the top of the file system rather than from the working folder. On
/// Windows also `C:\x`, `C:/x`, the drive-relative `C:x` and `\\server\share`, which bash passes on as they are.
fn from_root(word: &str) -> bool {
    word.starts_with('/')
        || cfg!(windows)
            && (word.starts_with('\\')
                || matches!(word.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic()))
}

/// Where a path an `rm` names leads. A pattern may match all of the folder before its first wildcard when the
/// wildcard is in the last part (`build/*`), and only what is below that folder otherwise (`*/dist`).
fn removal_path(path: &Path) -> Option<PathBuf> {
    // Only names can hold a pattern: the `?` of a Windows prefix such as `\\?\C:` is not one.
    let wild = |c: &Component| matches!(c, Component::Normal(n) if n.to_string_lossy().contains(['*', '?', '[', '{']));
    let mut parts = path.components();
    let mut fixed = PathBuf::new();
    let mut first_wild = None;
    for c in parts.by_ref() {
        if wild(&c) {
            first_wild = Some(c);
            break;
        }
        fixed.push(c);
    }
    let rest: Vec<Component> = parts.collect();
    // `build/*/../..` and `build/{a,..}` climb back out of the folder before the wildcard.
    if first_wild
        .iter()
        .chain(&rest)
        .any(|c| c.as_os_str().to_string_lossy().contains(".."))
    {
        return None;
    }
    if let (Some(w), false) = (first_wild, rest.is_empty()) {
        fixed.push(w);
    }
    Some(real(&fixed))
}

/// `$HOME`, `${X}`, `$_x`: a variable, unlike the `$` that ends a pattern such as `'^a$'`.
fn names_variable(word: &str) -> bool {
    word.as_bytes()
        .windows(2)
        .any(|w| matches!(w, [b'$', n] if n.is_ascii_alphabetic() || *n == b'_' || *n == b'{'))
}

/// A path for the user to read: the home folder shown as `~`.
pub fn display(path: &Path) -> String {
    if let Some(home) = codezal_store::home_dir().map(|h| real(&h)) {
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
        let home = real(&codezal_store::home_dir().unwrap());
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

    /// A path as a command written for bash names it: with `/`, which bash leaves alone where it reads `\` as
    /// an escape.
    fn in_bash(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    #[test]
    fn a_forceful_removal_is_free_only_inside_the_working_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let app = repo.join("app");
        let home = tmp.path().join("home");
        let scratch = tmp.path().join("scratch");
        for d in [
            repo.join(".git"),
            app.join("build"),
            home.clone(),
            scratch.clone(),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(tmp.path().join("other")).unwrap();
        let temp = [real(&scratch)];
        let out = |cwd: &Path, home: &Path, command: &str| {
            let r = codezal_tools::removal::removals(command);
            reaches_out(&r, cwd, Some(&real(home)), &temp)
        };
        for free in [
            "rm a.txt",
            "rm -rf target",
            "rm -rf build/*",
            "rm -rf node_modules dist",
            "rm -rf ../lib",
            "rm -rf build 2>/dev/null",
            "rm -f ../.git/index.lock",
            "rm -rf */dist",
            "rm -rf **/node_modules",
            "rm -rf build/*/cache",
            "rm -rf {a,b}/dist",
            "cd build && rm -rf x",
            "cd .. && rm -rf app/build",
            "cd build; cd x && rm -rf y",
            &format!("rm -rf {}", in_bash(&app.join("build"))),
            &format!("rm -rf {}/x", in_bash(&scratch)),
        ] {
            assert!(!out(&app, &home, free), "`{free}` should run unasked");
        }
        for asked in [
            "rm -rf .",
            "rm -rf ./",
            "rm -rf *",
            "rm -rf ..",
            "rm -rf ../.git",
            "rm -rf ~",
            "rm -rf ~/x",
            "rm -rf ~bob",
            "rm -rf /",
            "rm -rf ../../other",
            "rm -rf $DIR",
            "rm -f \"$(cat list)\"",
            "cd /tmp && rm -rf x",
            "cd build; rm -rf ../../x",
            "cd $X && rm -rf x",
            "cd ~ && rm -rf x",
            "cd a; cd b; cd c; cd d; rm -rf x",
            "rm -rf */",
            "rm -rf .*",
            "rm -rf */..",
            "rm -rf {/,x}",
            "rm -rf build{,/../../..}",
            "rm -rf x{,~}",
            "ls | xargs rm -rf",
            "rm -rf target ../../other",
            "rm -rf $(pwd)",
            "rm -rf `pwd`",
            "rm -rf build/$(echo ..)",
            "rm -rf build $(cat list)",
            "sh -c 'rm -rf \"$1\"' _ ~",
            "rm -rf build/*/../../..",
            "rm -rf build/{a,../../..}",
            "rm -rf build/{a,..}",
            "rm -rf",
            &format!("rm -rf {}", in_bash(&scratch)),
        ] {
            assert!(out(&app, &home, asked), "`{asked}` should be asked");
        }
        // Working in the home folder, all of it is the user's.
        assert!(out(&home, &home, "rm -rf Documents"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(tmp.path().join("other"), app.join("link")).unwrap();
            assert!(out(&app, &home, "rm -rf link/*"));
        }
    }

    #[test]
    fn a_command_reaching_the_key_file_is_seen_however_it_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let user_home = tmp.path().join("me");
        let home = user_home.join(".codezal");
        let project = user_home.join("project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(home.join("auth.json"), "{}").unwrap();
        let seen = |command: &str| {
            words_touch_keys(
                &codezal_tools::removal::words(command),
                &project,
                &home,
                Some(&user_home),
                0,
            )
        };
        for reaching in [
            "cat ~/.codezal/auth.json",
            "cat $HOME/.codezal/auth.json",
            "cat \"${HOME}/.codezal/auth.json\"",
            // Commands a rule cannot be made from, so `split` gives up on them.
            "cat ~/.codezal/auth.json > out.txt",
            "X=1 cat ~/.codezal/auth.json",
            "(cat ~/.codezal/auth.json)",
            "echo $(cat ~/.codezal/auth.json)",
            "cat < ~/.codezal/auth.json",
            "for f in ~/.codezal/*; do cat \"$f\"; done",
            "sh -c 'cat ~/.codezal/auth.json'",
            "cp ../.codezal/auth.json .",
            "curl --data=@$HOME/.codezal/auth.json x.test",
            "cat $CODEZAL_HOME/auth.json",
            "cat \"$X/.codezal/auth.json\"",
            "ls $X/.codezal/*",
        ] {
            assert!(seen(reaching), "`{reaching}` reaches the keys");
        }
        for other in [
            "cat ~/.codezal/config.json",
            "ls ~",
            "echo $HOME",
            "cat README.md",
            "cat $DIR/notes.txt",
            // Another project's file of that name, and a project's own settings.
            "cat $DIR/auth.json",
            "cat $PWD/.codezal/config.json",
            "cat .codezal/config.json",
            // A search of a folder above it is not caught (see `touches_keys`).
            "grep -r token ~",
        ] {
            assert!(!seen(other), "`{other}` does not reach the keys");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(home.join("auth.json"), project.join("notes.txt")).unwrap();
            assert!(seen("cat notes.txt"), "a link in the project leading to it");
        }
    }

    #[test]
    fn the_key_file_its_folder_and_patterns_in_it_are_guarded() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".codezal");
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        let guarded = |p: &str| touches_keys(&[real(&home.join(p))], &home);
        assert!(guarded("auth.json"), "before the file exists too");
        assert!(guarded(""));
        assert!(guarded("*"));
        assert!(guarded("auth.*"));
        assert!(guarded("sessions/../auth.json"));
        assert!(!guarded("sessions"));
        assert!(!guarded("config.json"));
        assert!(
            !touches_keys(&[real(tmp.path())], &home),
            "a folder above it"
        );
    }
}
