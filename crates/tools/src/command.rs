//! What "always allow" remembers for a shell command.
//!
//! Remembering the `bash` tool as a whole would let every later command run unasked after one `ls`. Instead a
//! command is split into the simple commands it runs (`a && b | c` is three), and each gets a rule made of its
//! first words: `git push origin main` gives `git push *`. A later command runs unasked only when every one of
//! its simple commands starts with the words of a remembered rule.
//!
//! The split is deliberately narrow. A command it does not fully understand (a substitution, a subshell or
//! group, a heredoc, a redirect into a file, a variable or an assignment where the program's name goes, a shell
//! keyword) is not split at all; such a command is asked about every time and can never match a rule, since its
//! words may not say what it runs. Programs whose job is to run another command (`sudo`, `xargs`, `sh`, `find`
//! with its `-exec`) get no rule either: `sudo *` would cover everything.

use std::fmt;

/// Words that make up the start of a remembered command. `exact` rules came from a command shorter than its
/// usual prefix (a bare `git`) and cover only that command, never `git` with any arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    words: Vec<String>,
    exact: bool,
}

impl Rule {
    /// A rule as written in a settings file: a command's first words, ending in ` *` when it covers the command
    /// with any arguments (`git push *`) and without when it covers only that command (`git status`).
    pub fn parse(text: &str) -> Option<Rule> {
        let text = text.trim();
        let (body, exact) = match text.strip_suffix('*') {
            Some(body) if body.ends_with(' ') => (body, false),
            Some(_) => return None,
            None => (text, true),
        };
        let mut commands = split(body)?;
        if commands.len() != 1 {
            return None;
        }
        let words = commands.pop()?;
        if words.is_empty() {
            return None;
        }
        Some(Rule { words, exact })
    }

    /// Whether this rule covers a simple command, compared word by word, so `git push` never covers
    /// `git pushx`.
    pub fn covers(&self, command: &[String]) -> bool {
        if self.exact {
            command == self.words.as_slice()
        } else {
            command.starts_with(&self.words)
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let words: Vec<String> = self.words.iter().map(|w| quote(w)).collect();
        f.write_str(&words.join(" "))?;
        if !self.exact {
            f.write_str(" *")?;
        }
        Ok(())
    }
}

fn quote(w: &str) -> String {
    if w.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:@%+,".contains(c))
    {
        w.to_string()
    } else {
        format!("'{}'", w.replace('\'', r"'\''"))
    }
}

/// Programs that run a command given in their arguments, so their first words say nothing about what runs.
pub(crate) const RUNS_OTHERS: &[&str] = &[
    "sudo",
    "doas",
    "su",
    "env",
    "xargs",
    "eval",
    "exec",
    "command",
    "builtin",
    "nohup",
    "time",
    "timeout",
    "nice",
    "ionice",
    "watch",
    "strace",
    "dtrace",
    "bash",
    "sh",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "source",
    ".",
    "find",
    "parallel",
    "script",
    "chroot",
    "unshare",
    "caffeinate",
    "trap",
];

/// Shell words that begin something other than a simple command.
pub(crate) const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "case", "esac", "for", "select", "while", "until", "do",
    "done", "in", "function", "coproc", "{", "}", "!", "[[", "]]",
];

/// Programs whose second word names what they do (`git push`, `cargo test`).
const SUBCOMMANDS: &[&str] = &[
    "git",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "npx",
    "pnpx",
    "bunx",
    "cargo",
    "rustup",
    "go",
    "deno",
    "docker",
    "podman",
    "kubectl",
    "helm",
    "brew",
    "apt",
    "apt-get",
    "pip",
    "pip3",
    "uv",
    "poetry",
    "gem",
    "bundle",
    "composer",
    "mvn",
    "gradle",
    "make",
    "dotnet",
    "swift",
    "terraform",
    "systemctl",
    "launchctl",
    "defaults",
    "xcrun",
    "nix",
];

/// Programs whose third word does (`gh pr view`, `aws s3 cp`), and pairs that work the same way.
const SUBSUBCOMMANDS: &[&str] = &["gh", "aws", "gcloud", "az"];
const SUBSUBCOMMAND_PAIRS: &[(&str, &str)] = &[
    ("npm", "run"),
    ("pnpm", "run"),
    ("yarn", "run"),
    ("bun", "run"),
    ("uv", "run"),
    ("poetry", "run"),
    ("docker", "compose"),
    ("git", "stash"),
    ("git", "remote"),
];

/// Programs that run the code they are given. One approved script must not let any code run: `python3 *` would
/// cover `python3 -c '<anything>'`. Their rule names the script (`python3 manage.py *`) or the module
/// (`python3 -m pytest *`), and code given inline (`-c`, `-e`), read from stdin or behind another flag gets none.
const INTERPRETERS: &[&str] = &[
    "python",
    "pypy",
    "pypy3",
    "node",
    "nodejs",
    "perl",
    "ruby",
    "php",
    "lua",
    "rscript",
    "osascript",
    "tsx",
    "ts-node",
    "pwsh",
    "powershell",
];

/// A program's name as the lists hold it. Lowercase: on a case-insensitive disk `SUDO` runs `sudo`.
fn program_name(word: &str) -> String {
    word.rsplit('/').next().unwrap_or(word).to_lowercase()
}

fn interpreter(name: &str) -> bool {
    // `python3`, `python3.12` too.
    let versioned = name
        .strip_prefix("python")
        .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.'));
    versioned || INTERPRETERS.contains(&name)
}

/// How many words of an interpreter's command its rule takes: the interpreter and the script, or the interpreter,
/// `-m` and the module. A bare interpreter gets one more than it has, so its rule covers only that very command.
fn interpreter_words(command: &[String]) -> Option<usize> {
    match command.get(1).map(String::as_str) {
        None => Some(2),
        Some("-m") => command
            .get(2)
            .filter(|module| !module.starts_with('-'))
            .map(|_| 3),
        Some(w) if w.starts_with(['-', '+']) => None,
        Some(_) => Some(2),
    }
}

/// The rule "always allow" would remember for a simple command, or `None` when it offers none.
pub fn rule(command: &[String]) -> Option<Rule> {
    let name = program_name(command.first()?);
    let name = name.as_str();
    if RUNS_OTHERS.contains(&name) {
        return None;
    }
    let second = command.get(1).map(String::as_str);
    // `uv run python3 x.py` runs the interpreter as `python3 x.py` would.
    let wrapped = matches!((name, second), ("uv" | "poetry", Some("run")))
        && command
            .get(2)
            .is_some_and(|w| interpreter(&program_name(w)));
    let (len, flags_checked) = if wrapped {
        (2 + interpreter_words(command.get(2..)?)?, true)
    } else if interpreter(name) {
        (interpreter_words(command)?, true)
    } else if SUBSUBCOMMANDS.contains(&name)
        || second.is_some_and(|second| SUBSUBCOMMAND_PAIRS.contains(&(name, second)))
    {
        (3, false)
    } else if SUBCOMMANDS.contains(&name) {
        (2, false)
    } else {
        (1, false)
    };
    let words = command.get(..len).unwrap_or(command);
    let plain =
        |w: &String| !w.is_empty() && !w.contains(['$', '*', '?', '[', '{', '~', '=', '\\']);
    // A flag or toolchain before the subcommand (`git -C dir`, `cargo +nightly`) would make the rule cover
    // every subcommand.
    if !words.iter().all(plain)
        || (!flags_checked && words.iter().skip(1).any(|w| w.starts_with(['-', '+'])))
    {
        return None;
    }
    Some(Rule {
        words: words.to_vec(),
        exact: command.len() < len,
    })
}

/// The simple commands of a shell command as their words, with quotes removed and redirects to `/dev/null` or
/// to another descriptor dropped; `None` when the command uses anything else (see the module notes).
pub fn split(command: &str) -> Option<Vec<Vec<String>>> {
    let mut s = Splitter::default();
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => s.end_word()?,
            '\n' | ';' => s.end_command()?,
            '&' => match chars.peek() {
                Some('&') => {
                    chars.next();
                    s.end_command()?;
                }
                Some('>') => {
                    chars.next();
                    if chars.peek() == Some(&'>') {
                        chars.next();
                    }
                    s.end_word()?;
                    s.redirect(Redirect::Out)?;
                }
                _ => s.end_command()?,
            },
            '|' => {
                if matches!(chars.peek(), Some('|' | '&')) {
                    chars.next();
                }
                s.end_command()?;
            }
            '>' | '<' => {
                s.end_descriptor()?;
                let kind = match (c, chars.peek()) {
                    (_, Some('(')) | ('<', Some('<' | '>')) => return None,
                    (_, Some('&')) => {
                        chars.next();
                        Redirect::Descriptor
                    }
                    ('>', Some('>' | '|')) => {
                        chars.next();
                        Redirect::Out
                    }
                    ('>', _) => Redirect::Out,
                    _ => Redirect::In,
                };
                s.redirect(kind)?;
            }
            '(' | ')' | '`' => return None,
            '$' => {
                if matches!(chars.peek(), Some('(' | '\'' | '"')) {
                    return None;
                }
                s.push('$');
            }
            '\'' => {
                s.in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        ch => s.word.push(ch),
                    }
                }
            }
            '"' => {
                s.in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '`' => return None,
                        '$' if chars.peek() == Some(&'(') => return None,
                        '\\' => match chars.next()? {
                            '\n' => {}
                            ch @ ('$' | '`' | '"' | '\\') => s.word.push(ch),
                            ch => {
                                s.word.push('\\');
                                s.word.push(ch);
                            }
                        },
                        ch => s.word.push(ch),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(ch) => s.push(ch),
            },
            '#' if !s.in_word => {
                for ch in chars.by_ref() {
                    if ch == '\n' {
                        break;
                    }
                }
                s.end_command()?;
            }
            ch => s.push(ch),
        }
    }
    s.end_command()?;
    (!s.commands.is_empty()).then_some(s.commands)
}

#[derive(Clone, Copy, PartialEq)]
enum Redirect {
    /// Into a file: only `/dev/null` is understood, anything else writes somewhere a rule does not show.
    Out,
    In,
    /// `>&2`, `<&0`, `>&-`.
    Descriptor,
}

#[derive(Default)]
struct Splitter {
    commands: Vec<Vec<String>>,
    words: Vec<String>,
    word: String,
    in_word: bool,
    redirect: Option<Redirect>,
}

impl Splitter {
    fn push(&mut self, c: char) {
        self.word.push(c);
        self.in_word = true;
    }

    fn end_word(&mut self) -> Option<()> {
        if !self.in_word {
            return Some(());
        }
        let word = std::mem::take(&mut self.word);
        self.in_word = false;
        match self.redirect.take() {
            None => self.words.push(word),
            Some(Redirect::Out) if word != "/dev/null" => return None,
            Some(Redirect::Descriptor)
                if word != "-" && !word.chars().all(|c| c.is_ascii_digit()) =>
            {
                return None
            }
            // Reading a file from elsewhere hides a path the command's words do not show.
            Some(Redirect::In)
                if word.starts_with(['/', '~']) || word.contains("..") || word.contains('$') =>
            {
                return None
            }
            Some(_) => {}
        }
        Some(())
    }

    /// A number right before `>` or `<` names a descriptor (`2>`), not an argument.
    fn end_descriptor(&mut self) -> Option<()> {
        if self.in_word && !self.word.is_empty() && self.word.chars().all(|c| c.is_ascii_digit()) {
            self.word.clear();
            self.in_word = false;
            return Some(());
        }
        self.end_word()
    }

    fn redirect(&mut self, kind: Redirect) -> Option<()> {
        if self.redirect.is_some() {
            return None;
        }
        self.redirect = Some(kind);
        Some(())
    }

    fn end_command(&mut self) -> Option<()> {
        self.end_word()?;
        if self.redirect.is_some() {
            return None;
        }
        if let Some(program) = self.words.first() {
            if KEYWORDS.contains(&program.as_str()) || program.contains('=') {
                return None;
            }
            self.commands.push(std::mem::take(&mut self.words));
        }
        Some(())
    }
}

/// Programs that only read and print, whatever their arguments: they run in plan mode without asking.
const READS: &[&str] = &[
    "basename",
    "cat",
    "cmp",
    "comm",
    "cut",
    "df",
    "diff",
    "dirname",
    "du",
    "echo",
    "egrep",
    "false",
    "fgrep",
    "grep",
    "head",
    "id",
    "jq",
    "ls",
    "md5",
    "md5sum",
    "nl",
    "printf",
    "pwd",
    "readlink",
    "realpath",
    "sha1sum",
    "sha256sum",
    "shasum",
    "stat",
    "tail",
    "test",
    "tr",
    "true",
    "uname",
    "wc",
    "which",
    "whoami",
];

/// Git's subcommands that only read the repository.
const GIT_READS: &[&str] = &[
    "blame",
    "cat-file",
    "describe",
    "diff",
    "grep",
    "log",
    "ls-files",
    "ls-tree",
    "rev-parse",
    "shortlog",
    "show",
    "status",
];

/// Flags with which `git branch` only shows the branches.
const BRANCH_SHOWS: &[&str] = &[
    "-a",
    "-r",
    "-v",
    "-vv",
    "--all",
    "--remotes",
    "--show-current",
    "--verbose",
];

/// Flags with which `git config` reads settings rather than writes them.
const CONFIG_READS: &[&str] = &[
    "--get",
    "--get-all",
    "--get-regexp",
    "--list",
    "-l",
    "--show-origin",
    "--show-scope",
    "--name-only",
    "--null",
    "-z",
];

/// Flags that say which of `git config`'s files to read.
const CONFIG_SCOPES: &[&str] = &["--global", "--local", "--system", "--worktree"];

/// Flags that put `git branch` in its listing mode, where the words after them are patterns.
const BRANCH_LISTING: &[&str] = &[
    "--list",
    "-l",
    "--merged",
    "--no-merged",
    "--contains",
    "--no-contains",
];

/// Whether simple commands, as [`split`] gives them, only look around, a `cd` among them aside: a client shows
/// such a command with the reads. This decides nothing about permission; [`read_only`] does, and `cd` stays out
/// of it.
pub fn only_looks(commands: &[Vec<String>]) -> bool {
    let rest: Vec<&Vec<String>> = commands
        .iter()
        .filter(|c| c.first().is_none_or(|p| p != "cd"))
        .collect();
    !rest.is_empty() && rest.iter().all(|c| read_only(c))
}

/// Whether a simple command, as [`split`] gives it, only reads: a program from a fixed list whose arguments
/// cannot make it write a file or run another program. Anything else, a build or a test included, is not.
pub fn read_only(command: &[String]) -> bool {
    let Some((program, args)) = command.split_first() else {
        return false;
    };
    // Lowercase, as for the rules: on a case-insensitive disk `LS` runs `ls`.
    let name = program.rsplit('/').next().unwrap_or(program).to_lowercase();
    let has = |flags: &[&str]| {
        args.iter().any(|a| {
            flags
                .iter()
                .any(|f| a == f || a.starts_with(&format!("{f}=")))
        })
    };
    match name.as_str() {
        n if READS.contains(&n) => true,
        // `rg --pre` runs a program on each file.
        "rg" => !has(&["--pre"]),
        // `find` runs commands with -exec and deletes with -delete; -fprint and the like write files.
        "find" => !args.iter().any(|a| {
            a.starts_with("-exec")
                || a.starts_with("-ok")
                || a == "-delete"
                || a.starts_with("-fprint")
                || a == "-fls"
        }),
        // `sort -o` writes its output to a file.
        "sort" => !has(&["-o", "--output"]) && !args.iter().any(|a| a.starts_with("-o")),
        // `sed -n 10,20p file` only prints lines; any other script may write (`w`) or edit in place.
        "sed" => {
            args.first().is_some_and(|a| a == "-n")
                && args.get(1).is_some_and(|script| {
                    script
                        .chars()
                        .all(|c| c.is_ascii_digit() || ",$p;".contains(c))
                })
                && !args
                    .iter()
                    .any(|a| a.starts_with("-i") || a.starts_with("--in-place"))
        }
        "git" => {
            let Some((sub, rest)) = args.split_first() else {
                return false;
            };
            if GIT_READS.contains(&sub.as_str()) {
                // `--output` writes a diff or log to a file; an external diff tool runs a program.
                return !has(&["--output", "--ext-diff"]);
            }
            match sub.as_str() {
                // `git branch` alone, or with flags that only list. Asking which branches are merged or hold a
                // commit lists them too, and the words after such a flag are patterns to match, not branches to
                // make.
                "branch" => {
                    let flag = |a: &str, f: &str| a == f || a.starts_with(&format!("{f}="));
                    let lists = |a: &str| BRANCH_LISTING.iter().any(|f| flag(a, f));
                    let listing = rest.iter().any(|a| lists(a));
                    rest.iter().all(|a| {
                        BRANCH_SHOWS.contains(&a.as_str())
                            || lists(a)
                            || (listing && !a.starts_with('-'))
                    })
                }
                // Listing worktrees and showing stashes change nothing; their other subcommands add, move or drop
                // something.
                "worktree" => {
                    rest.first().is_some_and(|s| s == "list")
                        && rest
                            .iter()
                            .skip(1)
                            .all(|a| ["--porcelain", "--verbose", "-v", "-z"].contains(&a.as_str()))
                }
                "stash" => {
                    rest.first().is_some_and(|s| s == "list" || s == "show")
                        && !has(&["--output", "--ext-diff"])
                }
                // Reading a setting or listing them; without a reading flag `git config name value` sets one.
                "config" => {
                    let reads = rest.first().is_some_and(|s| s == "get" || s == "list")
                        || rest.iter().any(|a| CONFIG_READS.contains(&a.as_str()));
                    reads
                        && rest.iter().all(|a| {
                            !a.starts_with('-')
                                || CONFIG_READS.contains(&a.as_str())
                                || CONFIG_SCOPES.contains(&a.as_str())
                        })
                }
                // The remotes and their addresses; its other subcommands add, rename or change them.
                "remote" => {
                    rest.iter().all(|a| a == "-v" || a == "--verbose")
                        || rest.first().is_some_and(|s| s == "get-url")
                            && rest
                                .iter()
                                .skip(1)
                                .all(|a| !a.starts_with('-') || a == "--all")
                }
                _ => false,
            }
        }
        // GitHub's CLI listing and showing runs, pull requests, issues and the like. `--web` opens a browser,
        // `gh api` can change anything, and the other subcommands create, edit, close or download something.
        "gh" => {
            let reads = match (
                args.first().map(String::as_str),
                args.get(1).map(String::as_str),
            ) {
                (Some("status"), _) | (Some("search"), Some(_)) => true,
                (Some(group), Some(verb)) => GH_READS
                    .iter()
                    .any(|(g, verbs)| *g == group && verbs.contains(&verb)),
                _ => false,
            };
            reads && !has(&["--web", "-w"])
        }
        _ => false,
    }
}

/// The `gh` subcommands that only list or show, by the group they belong to.
const GH_READS: &[(&str, &[&str])] = &[
    ("run", &["list", "view"]),
    ("pr", &["list", "view", "diff", "checks", "status"]),
    ("issue", &["list", "view", "status"]),
    ("repo", &["list", "view"]),
    ("release", &["list", "view"]),
    ("workflow", &["list", "view"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_rule_reads_as_it_is_shown() {
        let w = |c: &str| split(c).unwrap().remove(0);
        let push = Rule::parse("git push *").unwrap();
        assert_eq!(push.to_string(), "git push *");
        assert!(push.covers(&w("git push origin main")) && push.covers(&w("git push")));
        assert!(!push.covers(&w("git pushx")));
        let status = Rule::parse(" git status ").unwrap();
        assert_eq!(status.to_string(), "git status");
        assert!(status.covers(&w("git status")) && !status.covers(&w("git status -s")));
        assert_eq!(Rule::parse("'rm' -rf *").unwrap().to_string(), "rm -rf *");
        for bad in ["", "*", "git push*", "a && b", "ls; rm x"] {
            assert!(Rule::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_command_that_only_looks_may_change_folder_first() {
        let looks = |c: &str| split(c).is_some_and(|c| only_looks(&c));
        assert!(looks(
            "cd /Users/me/code && sed -n 120,180p src/view.rs | head -40"
        ));
        assert!(looks("grep -rn \"Thought(\" crates/tui/src | head; ls"));
        assert!(!looks("cd /x"), "nothing is looked at");
        assert!(!looks("cd /x && cargo test"));
        assert!(
            !looks("cat a > b"),
            "a redirect to a file is not split at all"
        );
        assert!(!looks("cat a | tee b"));
    }

    #[test]
    fn only_commands_that_read_count_as_read_only() {
        let ro = |c: &str| split(c).unwrap().iter().all(|cmd| read_only(cmd));
        for c in [
            "ls -la src",
            "cat a.rs | head -20",
            "rg -n 'fn main' crates && wc -l x",
            "git log --oneline -5",
            "git diff HEAD~1 -- src",
            "git branch -a",
            "git branch --no-merged",
            "git branch --merged main -v",
            "git branch --list 'fix-*'",
            "git worktree list --porcelain",
            "git stash list",
            "git stash show -p stash@{0}",
            "git config --get core.hooksPath",
            "git config --show-origin --show-scope --get-all core.hooksPath",
            "git config --global --list",
            "git config get user.name",
            "git remote -v",
            "git remote get-url origin",
            "find . -name '*.rs'",
            "sed -n 10,20p file.rs",
            "sort names.txt",
            "/usr/bin/LS",
            "gh run list --workflow ci.yml -L 4",
            "gh run view 4757 --log-failed | tail -30 | cut -c1-300",
            "gh pr view 12 --json title -q .title",
            "gh pr checks 12",
            "gh status",
            "gh search issues crash",
        ] {
            assert!(ro(c), "{c}");
        }
        for c in [
            "rm -rf target",
            "ls; python x.py",
            "cargo test",
            "git commit -m x",
            "git branch new-one",
            "git branch -d --merged old",
            "git worktree add ../x",
            "git worktree remove ../x",
            "git stash",
            "git stash drop",
            "git stash show --output=x",
            "git config core.hooksPath .githooks",
            "git config --unset core.hooksPath",
            "git config --get x --add y z",
            "git config --list --edit",
            "git remote add up https://x",
            "git remote set-url origin https://x",
            "git diff --output=patch.txt",
            "git -C other status",
            "find . -name x -delete",
            "find . -exec rm {} ;",
            "sed -i s/a/b/ f",
            "sed s/a/b/w out f",
            "sort -o out in",
            "rg --pre ./x pattern",
            "npm install",
            "gh api -X DELETE repos/a/b",
            "gh pr merge 12",
            "gh pr checkout 12",
            "gh run download 4757",
            "gh run rerun 4757",
            "gh issue view 3 --web",
            "gh pr view -w",
            "gh run",
        ] {
            assert!(!ro(c), "{c}");
        }
        // What the split does not take, such as a redirect into a file, never gets this far.
        assert_eq!(split("cat a > b"), None);
    }

    fn words(command: &str) -> Vec<Vec<String>> {
        split(command).unwrap_or_else(|| panic!("`{command}` should split"))
    }

    fn rules(command: &str) -> Option<Vec<String>> {
        words(command)
            .iter()
            .map(|c| rule(c).map(|r| r.to_string()))
            .collect()
    }

    #[test]
    fn splits_lists_and_pipes_into_simple_commands() {
        assert_eq!(
            words("cargo build && cargo test -p x | tail -5; ls 'a b' \"c d\"\necho hi &"),
            [
                vec!["cargo", "build"],
                vec!["cargo", "test", "-p", "x"],
                vec!["tail", "-5"],
                vec!["ls", "a b", "c d"],
                vec!["echo", "hi"],
            ]
        );
        assert_eq!(
            words("make 2>&1 >/dev/null || true # done"),
            [vec!["make"], vec!["true"]]
        );
        assert_eq!(words("2>/dev/null git push"), [vec!["git", "push"]]);
        assert_eq!(words("wc -l < in.txt"), [vec!["wc", "-l"]]);
        assert_eq!(words("echo a\\ b \\\n c"), [vec!["echo", "a b", "c"]]);
    }

    #[test]
    fn refuses_what_it_cannot_see_through() {
        for command in [
            "echo $(rm -rf /)",
            "echo `id`",
            "echo \"$(id)\"",
            "echo \"`id`\"",
            "(cd /tmp && rm x)",
            "{ rm x; }",
            "cat <<EOF\nx\nEOF",
            "cat <<< hi",
            "diff <(ls a) <(ls b)",
            "echo hi > ~/.bashrc",
            "echo hi >> notes.txt",
            "echo hi &> out",
            "echo hi >&file",
            "echo hi >",
            "wc -l < ~/.ssh/id_rsa",
            "wc -l < /etc/passwd",
            "wc -l < ../x",
            "FOO=1 git push",
            "PATH=/tmp git status",
            "if true; then rm x; fi",
            "for f in *; do rm $f; done",
            "! rm x",
            "echo $'\\x41'",
            "echo 'unterminated",
            "echo \"unterminated",
            "",
            "   ",
        ] {
            assert_eq!(split(command), None, "{command:?}");
        }
    }

    #[test]
    fn rules_use_a_programs_first_meaningful_words() {
        assert_eq!(rules("git push origin main").unwrap(), ["git push *"]);
        assert_eq!(rules("git stash pop").unwrap(), ["git stash pop *"]);
        assert_eq!(rules("GIT push origin").unwrap(), ["GIT push *"]);
        assert_eq!(rules("gh pr view 12").unwrap(), ["gh pr view *"]);
        assert_eq!(
            rules("npm run build -- --watch").unwrap(),
            ["npm run build *"]
        );
        assert_eq!(rules("npm install").unwrap(), ["npm install *"]);
        assert_eq!(rules("ls -la src").unwrap(), ["ls *"]);
        assert_eq!(
            rules("./scripts/check.sh").unwrap(),
            ["./scripts/check.sh *"]
        );
        assert_eq!(
            rules("cargo build && cargo test").unwrap(),
            ["cargo build *", "cargo test *"]
        );
        // Shorter than the usual prefix: only that very command, not every `git` command.
        assert_eq!(rules("git").unwrap(), ["git"]);
        assert_eq!(rules("npm run").unwrap(), ["npm run"]);
    }

    #[test]
    fn an_interpreters_rule_names_the_script_or_module_and_never_inline_code() {
        let rule_of = |c: &str| rule(&words(c)[0]).map(|r| r.to_string());
        assert_eq!(
            rule_of("python3 manage.py runserver").as_deref(),
            Some("python3 manage.py *")
        );
        assert_eq!(
            rule_of("python3.12 tools/gen.py").as_deref(),
            Some("python3.12 tools/gen.py *")
        );
        assert_eq!(
            rule_of("python3 -m pytest -x tests").as_deref(),
            Some("python3 -m pytest *")
        );
        assert_eq!(
            rule_of("node server.js --port 3000").as_deref(),
            Some("node server.js *")
        );
        assert_eq!(
            rule_of("/usr/bin/perl x.pl").as_deref(),
            Some("/usr/bin/perl x.pl *")
        );
        assert_eq!(
            rule_of("uv run python3 -m pytest").as_deref(),
            Some("uv run python3 -m pytest *")
        );
        // A bare interpreter reads code from stdin: only that very command.
        assert_eq!(rule_of("python3").as_deref(), Some("python3"));
        // Code given inline, or behind any flag, could be anything.
        for c in [
            "python3 -c pass",
            "node -e 1",
            "perl -e 1",
            "ruby -e 1",
            "python3 -",
            "python3 -m",
            "python3 -u x.py",
            "uv run python -c 1",
        ] {
            assert_eq!(rule_of(c), None, "{c}");
        }
        // A wrapper that runs something else keeps its usual rule.
        assert_eq!(
            rule_of("uv run pytest -x").as_deref(),
            Some("uv run pytest *")
        );
        let r = rule(&words("python3 manage.py migrate")[0]).unwrap();
        assert!(r.covers(&words("python3 manage.py test")[0]));
        assert!(!r.covers(&words("python3 -c manage.py")[0]));
        assert!(!r.covers(&words("python3 other.py")[0]));
    }

    #[test]
    fn offers_no_rule_where_the_first_words_hide_what_runs() {
        for command in [
            "sudo rm -rf /",
            "SUDO rm -rf /",
            "/usr/bin/Sudo ls",
            "/usr/bin/sudo ls",
            "env X=1 rm x",
            "xargs rm",
            "sh -c 'rm x'",
            "bash script.sh",
            "find . -exec rm {} ;",
            "timeout 5 rm x",
            "git -C /elsewhere push",
            "cargo +nightly build",
            "$EDITOR file",
            "~/bin/tool",
            "git $SUB",
            "*.sh",
            "ls && sudo rm x",
        ] {
            assert_eq!(rules(command), None, "{command:?}");
        }
    }

    #[test]
    fn rules_cover_commands_word_by_word() {
        let rule_for = |c: &str| rule(&words(c)[0]).unwrap();
        let covers = |r: &Rule, c: &str| words(c).iter().all(|w| r.covers(w));
        let push = rule_for("git push origin");
        assert!(covers(&push, "git push"));
        assert!(covers(&push, "git push --force origin main"));
        assert!(!covers(&push, "git pushx"));
        assert!(!covers(&push, "git pull"));
        let bare = rule_for("git");
        assert!(covers(&bare, "git"));
        assert!(!covers(&bare, "git push"));
        let ls = rule_for("ls");
        assert!(covers(&ls, "ls -la"));
        assert!(!covers(&ls, "lsof"));
    }

    #[test]
    fn shows_odd_words_quoted() {
        let r = rule(&["./my tool".to_string()]).unwrap();
        assert_eq!(r.to_string(), "'./my tool' *");
    }
}
