//! The recursive or forced `rm` commands a shell command runs, for the check that asks before one deletes what
//! lies outside the working folder, in every permission mode.
//!
//! Unlike [`crate::command::split`], which gives up on anything it does not fully understand, this reads every
//! command it can find: inside `$( )`, back quotes and subshells, after `if` or `do`, in scripts given to `sh -c`,
//! `eval` or `trap`, and run by `sudo`, `env`, `xargs` or `find -exec`. Reading too much only asks once more;
//! reading too little would let a deletion through unasked.

use crate::command::{KEYWORDS, RUNS_OTHERS};

/// How deep scripts inside scripts are read before the command counts as unreadable.
const MAX_DEPTH: usize = 8;

/// Programs that hand the command they run arguments of their own (`find -exec rm {}`, `xargs rm`).
const FEEDS_ARGUMENTS: &[&str] = &["xargs", "find", "parallel"];

/// Programs that change the folder the commands after them run in, other than a `cd` that names its folder.
const MOVES: &[&str] = &["cd", "pushd", "popd"];

#[derive(Debug, Default, PartialEq)]
pub struct Removals {
    /// Whether a recursive or forced `rm` runs at all.
    pub found: bool,
    /// What those `rm` commands name.
    pub targets: Vec<Target>,
    /// Whether some target cannot be read from the words: an `rm` gets its arguments from another program, a
    /// relative name follows a change to a folder the words do not name, or scripts nest too deep to read.
    pub unknown: bool,
    /// The folders `cd` named so far, while reading.
    folders: Vec<String>,
    /// Whether the command has changed to a folder the words do not name (`cd $X`, `cd -`, `popd`).
    lost: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// The name as written, with the quotes removed.
    pub path: String,
    /// The folders `cd` named before this `rm`, in order. Any of them may not have taken effect (a `cd` that
    /// failed, or ran in a subshell or an `if`), so a relative name is judged from each folder it may be in.
    pub after_cd: Vec<String>,
}

/// Every word of the commands a shell command runs, read as leniently as the deletions are: inside substitutions
/// and subshells, after keywords, and with redirect targets kept (`cat < x` reads `x`, `> x` writes it). For the
/// check that asks before a command reaches the saved API keys, where reading too much only asks once more.
pub fn words(command: &str) -> Vec<Vec<String>> {
    segments_of(command, true)
}

pub fn removals(command: &str) -> Removals {
    let mut out = Removals::default();
    read(command, 0, &mut out);
    out
}

fn read(script: &str, depth: usize, out: &mut Removals) {
    if depth > MAX_DEPTH {
        out.found = true;
        out.unknown = true;
        return;
    }
    for words in segments(script) {
        command(&words, depth, out);
    }
}

fn command(words: &[String], depth: usize, out: &mut Removals) {
    // A substitution runs whatever program it is an argument of.
    for w in words {
        if w.contains("$(") || w.contains('`') {
            read(w, depth + 1, out);
        }
    }
    let Some(start) = words
        .iter()
        .position(|w| !KEYWORDS.contains(&w.as_str()) && !is_assignment(w))
    else {
        return;
    };
    let Some((program, args)) = words.get(start..).and_then(<[String]>::split_first) else {
        return;
    };
    let name = program_name(program);
    if name == "cd" {
        let folder = args.iter().find(|a| !(a.len() > 1 && a.starts_with('-')));
        match folder.map(String::as_str) {
            None => out.folders.push("~".into()),
            Some(f)
                if f == "-"
                    || f.contains(['$', '`'])
                    || (f.starts_with('~') && f != "~" && !f.starts_with("~/")) =>
            {
                out.lost = true
            }
            Some(f) => out.folders.push(f.to_string()),
        }
    } else if MOVES.contains(&name.as_str()) {
        out.lost = true;
    } else if name == "rm" {
        rm(args, false, out);
    } else if RUNS_OTHERS.contains(&name.as_str()) {
        let fed = FEEDS_ARGUMENTS.contains(&name.as_str());
        for (i, w) in args.iter().enumerate() {
            if program_name(w) == "rm" {
                if let Some((_, tail)) = args.split_at_checked(i + 1) {
                    rm(tail, fed, out);
                }
                return;
            }
            if w.contains(|c: char| c.is_whitespace() || ";&|".contains(c)) {
                read(w, depth + 1, out);
            }
        }
    }
}

/// An `rm` with these arguments, counted when it deletes recursively or by force. Options after the names count
/// too, as GNU `rm` takes them there.
fn rm(args: &[String], fed: bool, out: &mut Removals) {
    let mut forceful = false;
    let mut targets = Vec::new();
    let mut options = true;
    for a in args {
        if options && a == "--" {
            options = false;
        } else if options && a.len() > 1 && a.starts_with('-') {
            forceful |= match a.strip_prefix("--") {
                Some(long) => long == "recursive" || long == "force",
                None => a[1..].contains(['r', 'R', 'f']),
            };
        } else {
            targets.push(a.clone());
        }
    }
    if forceful {
        out.found = true;
        // With no name to read, what it deletes comes from somewhere the words do not show.
        out.unknown |= fed || targets.is_empty();
        let relative = |t: &String| !t.starts_with(['/', '~']);
        out.unknown |= out.lost && targets.iter().any(relative);
        let after_cd = out.folders.clone();
        out.targets.extend(targets.into_iter().map(|path| Target {
            path,
            after_cd: after_cd.clone(),
        }));
    }
}

/// The name a program is found by, lowercase: on a case-insensitive disk `RM` runs `rm`.
fn program_name(word: &str) -> String {
    word.rsplit('/').next().unwrap_or(word).to_lowercase()
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The simple commands of a script as words with quotes removed, anything that separates two commands taken as
/// a separator, and redirect targets left out (they are not what `rm` deletes).
fn segments(script: &str) -> Vec<Vec<String>> {
    segments_of(script, false)
}

fn segments_of(script: &str, keep_redirects: bool) -> Vec<Vec<String>> {
    let mut s = Segments {
        keep_redirects,
        ..Default::default()
    };
    let mut chars = script.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => s.end_word(),
            '\n' | ';' | '|' | '(' | ')' => s.end_segment(),
            // The first back quote opens a substitution, the next one closes it.
            '`' if s.in_backticks => {
                s.in_backticks = false;
                s.end_segment();
            }
            '`' => {
                s.in_backticks = true;
                s.substitution();
            }
            '&' if chars.peek() == Some(&'>') => {
                chars.next();
                while chars.next_if_eq(&'>').is_some() {}
                s.redirect();
            }
            '&' => s.end_segment(),
            '>' | '<' => {
                // `2>` names a descriptor; `>&2`, `>>` and `>|` are one operator.
                if !s.word.is_empty() && s.word.chars().all(|c| c.is_ascii_digit()) {
                    s.word.clear();
                    s.in_word = false;
                }
                while chars.next_if(|c| matches!(c, '>' | '&' | '|')).is_some() {}
                s.redirect();
            }
            '$' if chars.peek() == Some(&'(') => {
                chars.next();
                s.substitution();
            }
            '\'' => {
                s.in_word = true;
                for ch in chars.by_ref() {
                    if ch == '\'' {
                        break;
                    }
                    s.word.push(ch);
                }
            }
            '"' => {
                s.in_word = true;
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('\n') | None => {}
                            Some(ch @ ('$' | '`' | '"' | '\\')) => s.word.push(ch),
                            Some(ch) => {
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
                s.end_segment();
            }
            ch => s.push(ch),
        }
    }
    s.end_segment();
    s.segments
}

#[derive(Default)]
struct Segments {
    segments: Vec<Vec<String>>,
    words: Vec<String>,
    word: String,
    in_word: bool,
    /// The next word is a redirect target.
    skip: bool,
    /// Whether redirect targets stay among the words.
    keep_redirects: bool,
    in_backticks: bool,
}

impl Segments {
    fn push(&mut self, c: char) {
        self.word.push(c);
        self.in_word = true;
    }

    fn end_word(&mut self) {
        if !self.in_word {
            return;
        }
        let word = std::mem::take(&mut self.word);
        self.in_word = false;
        if std::mem::take(&mut self.skip) {
            return;
        }
        self.words.push(word);
    }

    /// The start or end of a substitution, whose commands are read as commands of their own. A `$` stays in the
    /// word it was part of: `rm -rf $(pwd)` names a target that cannot be known before the command runs.
    fn substitution(&mut self) {
        if self.in_word || !self.words.is_empty() {
            self.push('$');
        }
        self.end_segment();
    }

    fn redirect(&mut self) {
        self.end_word();
        self.skip = !self.keep_redirects;
    }

    fn end_segment(&mut self) {
        self.end_word();
        self.skip = false;
        if !self.words.is_empty() {
            self.segments.push(std::mem::take(&mut self.words));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_redirect_targets_and_what_substitutions_run() {
        let all = |c: &str| words(c).concat();
        assert!(all("cat ~/k > /tmp/out").contains(&"/tmp/out".to_string()));
        assert!(all("cat < ~/k").contains(&"~/k".to_string()));
        assert!(all("X=1 cat \"$HOME/k\" 2>err").contains(&"$HOME/k".to_string()));
        assert!(all("echo $(cat ~/k)").contains(&"~/k".to_string()));
        assert!(all("for f in ~/d/*; do cat \"$f\"; done").contains(&"~/d/*".to_string()));
        // The deletions' reader still leaves redirect targets out.
        assert_eq!(segments("rm -rf x > log"), [["rm", "-rf", "x"]]);
    }

    fn targets(command: &str) -> Vec<String> {
        let r = removals(command);
        assert!(r.found, "`{command}` should count");
        r.targets.into_iter().map(|t| t.path).collect()
    }

    #[test]
    fn counts_rm_only_when_recursive_or_forced() {
        for plain in [
            "rm a.txt",
            "rm -i a",
            "rm -v -- -rf",
            "git rm -rf src",
            "echo rm -rf /",
            "grep -r rm .",
            "rmdir x",
            "ls",
        ] {
            assert!(!removals(plain).found, "`{plain}`");
        }
        assert_eq!(targets("rm -rf target"), ["target"]);
        assert_eq!(targets("rm -r a b"), ["a", "b"]);
        assert_eq!(targets("rm -R a"), ["a"]);
        assert_eq!(targets("rm -f a.log"), ["a.log"]);
        assert_eq!(targets("rm --recursive a"), ["a"]);
        assert_eq!(targets("rm --force a"), ["a"]);
        assert_eq!(targets("rm -vfr a"), ["a"]);
        assert_eq!(targets("rm a -rf"), ["a"]);
        assert_eq!(targets("rm -rf -- -x"), ["-x"]);
        assert_eq!(targets("/bin/rm -rf a"), ["a"]);
        assert_eq!(targets("RM -rf a"), ["a"]);
        assert_eq!(targets(r"\rm -rf a"), ["a"]);
        assert_eq!(targets("r'm' -rf a"), ["a"]);
    }

    #[test]
    fn finds_rm_in_any_part_of_a_command() {
        assert_eq!(targets("cargo clean && rm -rf ~"), ["~"]);
        assert_eq!(targets("ls | rm -rf /"), ["/"]);
        assert_eq!(targets("true; rm -rf 'a b'"), ["a b"]);
        assert_eq!(targets("echo $(rm -rf /x)"), ["/x"]);
        assert_eq!(targets("echo \"$(rm -rf /x)\""), ["/x"]);
        assert_eq!(targets("echo `rm -rf /x`"), ["/x"]);
        assert_eq!(targets("(rm -rf /x)"), ["/x"]);
        assert_eq!(targets("{ rm -rf /x; }"), ["/x"]);
        assert_eq!(targets("if true; then rm -rf /x; fi"), ["/x"]);
        assert_eq!(targets("for f in a; do rm -rf /x; done"), ["/x"]);
        assert_eq!(targets("! rm -rf /x"), ["/x"]);
        assert_eq!(targets("X=1 rm -rf /x"), ["/x"]);
        assert_eq!(targets("rm -rf /x &"), ["/x"]);
        // A substitution outside quotes leaves a `$` in the target it is part of.
        assert_eq!(targets("rm -rf $(pwd)"), ["$"]);
        assert_eq!(targets("rm -rf `echo ~`"), ["$"]);
        assert_eq!(targets("rm -rf build/$(echo ..)"), ["build/$"]);
        assert_eq!(targets("rm -rf build $(cat list)"), ["build", "$"]);
        assert!(!removals("echo $(date)").found);
        assert!(!removals("ls `pwd`").found);
    }

    #[test]
    fn looks_through_programs_that_run_others() {
        assert_eq!(targets("sudo rm -rf /"), ["/"]);
        assert_eq!(targets("sudo -u root rm -rf /"), ["/"]);
        assert_eq!(targets("env X=1 rm -rf /"), ["/"]);
        assert_eq!(targets("timeout 5 nice rm -rf /"), ["/"]);
        assert_eq!(targets("sh -c 'rm -rf /'"), ["/"]);
        assert_eq!(targets("bash -lc \"cd x && rm -rf /\""), ["/"]);
        assert_eq!(targets("sudo sh -c 'rm -rf ~'"), ["~"]);
        assert_eq!(targets("eval 'rm -rf /'"), ["/"]);
        assert_eq!(targets("trap 'rm -rf /' EXIT"), ["/"]);
        // Whatever these hand to `rm` is not in the words.
        let fed = removals("find / -name x -exec rm -rf {} ;");
        assert!(fed.found && fed.unknown);
        let fed = removals("ls | xargs rm -rf");
        assert!(fed.found && fed.unknown);
        assert!(!removals("find . -exec rm {} ;").found);
    }

    #[test]
    fn leaves_redirect_targets_out() {
        assert_eq!(targets("rm -rf build 2>/dev/null"), ["build"]);
        assert_eq!(targets("rm -rf build >/tmp/log 2>&1"), ["build"]);
        assert_eq!(targets("rm -rf build &> /tmp/log"), ["build"]);
        assert_eq!(targets("rm -rf build >> log; ls"), ["build"]);
    }

    #[test]
    fn notes_a_change_of_folder_and_nesting_too_deep() {
        let r = removals("cd app && cd -P ../lib; rm -rf x");
        assert_eq!(r.targets[0].after_cd, ["app", "../lib"]);
        assert!(!r.unknown);
        assert_eq!(removals("cd; rm -rf x").targets[0].after_cd, ["~"]);
        assert!(removals("rm -rf x").targets[0].after_cd.is_empty());
        for lost in ["cd $X", "cd -", "cd ~bob", "pushd x", "cd `pwd`"] {
            assert!(removals(&format!("{lost} && rm -rf x")).unknown, "`{lost}`");
            assert!(
                !removals(&format!("{lost} && rm -rf /x")).unknown,
                "`{lost}`"
            );
        }
        let mut deep = "rm -rf x".to_string();
        for _ in 0..12 {
            deep = format!("sh -c '{}'", deep.replace('\'', r"'\''"));
        }
        let r = removals(&deep);
        assert!(r.found && r.unknown);
    }

    #[test]
    fn an_unterminated_quote_reads_to_the_end() {
        assert_eq!(targets("rm -rf 'a b"), ["a b"]);
        assert_eq!(targets("rm -rf \"/x"), ["/x"]);
    }
}
