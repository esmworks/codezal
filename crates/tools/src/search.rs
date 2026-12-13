//! Read-only search tools: grep, find and ls.
//!
//! The model could do all of this with bash, but then every search in the asking permission mode waits for the
//! user, and the output has no bounds the model can rely on. These tools never change anything, so they run
//! without asking; they skip what `.gitignore` ignores, as a developer's own search would, and cap their output.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read as _};
use std::path::{Path, PathBuf};

use codezal_protocol::acp::{ToolCallLocation, ToolKind};
use codezal_providers::ToolSpec;
use globset::{GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::builtin::MAX_BYTES;
use crate::{Tool, ToolContext, ToolOutput};

const GREP_LIMIT: usize = 100;
const FIND_LIMIT: usize = 1000;
const LS_LIMIT: usize = 500;
/// Longest line grep shows; minified files otherwise fill the output with one match.
const MAX_LINE_CHARS: usize = 500;
/// How much of a file is looked at to tell whether it is binary.
const BINARY_PROBE: usize = 8 * 1024;

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn num_arg(args: &Value, key: &str) -> Option<usize> {
    args.get(key)
        .and_then(Value::as_f64)
        .map(|n| n.max(0.0) as usize)
}

fn bool_arg(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// The search root a call names, or the working directory.
fn root(args: &Value, ctx: &ToolContext) -> PathBuf {
    match str_arg(args, "path") {
        Some(p) if !p.trim().is_empty() => ctx.resolve(p),
        _ => ctx.cwd.clone(),
    }
}

fn root_location(args: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
    let path = match str_arg(args, "path") {
        Some(p) if !p.trim().is_empty() => crate::resolve_path(cwd, p),
        _ => cwd.to_path_buf(),
    };
    vec![ToolCallLocation {
        path: path.display().to_string(),
        line: None,
    }]
}

/// A path as the model sees it: relative to the working directory when inside it, so it can be passed straight
/// to read or edit. On Windows with `/` between folders, as the bash it runs commands in writes them.
fn shown(path: &Path, cwd: &Path) -> String {
    let shown = path
        .strip_prefix(cwd)
        .ok()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(path)
        .display()
        .to_string();
    if cfg!(windows) {
        shown.replace('\\', "/")
    } else {
        shown
    }
}

/// A walk below `root` that skips what git ignores (also outside a repository) and `.git` itself, and keeps
/// other hidden files: `.github`, `.env.example` and the like are often what is looked for.
fn walker(root: &Path) -> ignore::Walk {
    WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| e.file_name() != ".git")
        .sort_by_file_name(|a, b| a.cmp(b))
        .build()
}

/// A glob against paths relative to the search root. Without a `/` it matches a name at any depth, which is how
/// people mean `*.rs`.
fn glob(pattern: &str) -> Result<(GlobMatcher, bool), String> {
    let pattern = pattern.trim().trim_start_matches("./");
    let whole_path = pattern.contains('/');
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map(|g| (g.compile_matcher(), whole_path))
        .map_err(|e| format!("invalid glob `{pattern}`: {e}"))
}

fn glob_matches(m: &(GlobMatcher, bool), path: &Path, root: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    if m.1 {
        m.0.is_match(rel)
    } else {
        rel.file_name().is_some_and(|n| m.0.is_match(n))
    }
}

fn clip_line(line: &str) -> String {
    match line.char_indices().nth(MAX_LINE_CHARS) {
        Some((i, _)) => format!("{}… [line truncated]", &line[..i]),
        None => line.to_string(),
    }
}

/// Collects output lines up to [`MAX_BYTES`].
struct Out {
    text: String,
    full: bool,
}

impl Out {
    fn new() -> Self {
        Out {
            text: String::new(),
            full: false,
        }
    }
    /// Adds a line; false once the output is full.
    fn push(&mut self, line: &str) -> bool {
        if self.full || self.text.len() + line.len() + 1 > MAX_BYTES {
            self.full = true;
            return false;
        }
        self.text.push_str(line);
        self.text.push('\n');
        true
    }
}

pub struct GrepTool;

#[async_trait::async_trait]
impl Tool for GrepTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "grep".into(),
            description: format!(
                "Search file contents for a pattern. Returns matching lines as `path:line: text`, paths relative to \
                 the working directory. Respects .gitignore and skips binary files. Output is truncated to \
                 {GREP_LIMIT} matches (or the given limit) or {}KB, and long lines to {MAX_LINE_CHARS} characters.",
                MAX_BYTES / 1024
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "Search pattern (regex or literal string)"},
                    "path": {"type": "string", "description": "Directory or file to search (default: current directory)"},
                    "glob": {"type": "string", "description": "Filter files by glob pattern relative to path, e.g. 'src/**/*.ts'. Without '/', e.g. '*.ts', it matches file names at any depth"},
                    "ignoreCase": {"type": "boolean", "description": "Case-insensitive search (default: false)"},
                    "literal": {"type": "boolean", "description": "Treat pattern as literal string instead of regex (default: false)"},
                    "context": {"type": "number", "description": "Number of lines to show before and after each match (default: 0)"},
                    "limit": {"type": "number", "description": "Maximum number of matches to return (default: 100)"}
                },
                "required": ["pattern"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Search
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        let pattern = str_arg(args, "pattern").unwrap_or("?");
        match str_arg(args, "path") {
            Some(p) if !p.trim().is_empty() => format!("Grep {pattern} in {p}"),
            _ => format!("Grep {pattern}"),
        }
    }
    fn locations(&self, args: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
        root_location(args, cwd)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(pattern) = str_arg(&args, "pattern").filter(|p| !p.is_empty()) else {
            return ToolOutput::error("missing `pattern`");
        };
        let source = if bool_arg(&args, "literal") {
            regex::escape(pattern)
        } else {
            pattern.to_string()
        };
        let re = match RegexBuilder::new(&source)
            .case_insensitive(bool_arg(&args, "ignoreCase"))
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                return ToolOutput::error(format!(
                    "invalid regex: {e}. Set literal: true to search for the text as it is."
                ))
            }
        };
        let filter = match str_arg(&args, "glob").filter(|g| !g.trim().is_empty()) {
            Some(g) => match glob(g) {
                Ok(m) => Some(m),
                Err(e) => return ToolOutput::error(e),
            },
            None => None,
        };
        let search = Grep {
            re,
            filter,
            context: num_arg(&args, "context").unwrap_or(0).min(20),
            limit: num_arg(&args, "limit").unwrap_or(GREP_LIMIT).max(1),
            root: root(&args, ctx),
            cwd: ctx.cwd.clone(),
            cancel: ctx.cancel.clone(),
        };
        match tokio::task::spawn_blocking(move || search.run()).await {
            Ok(out) => out,
            Err(e) => ToolOutput::error(format!("search failed: {e}")),
        }
    }
}

struct Grep {
    re: Regex,
    filter: Option<(GlobMatcher, bool)>,
    context: usize,
    limit: usize,
    root: PathBuf,
    cwd: PathBuf,
    cancel: CancellationToken,
}

impl Grep {
    fn run(&self) -> ToolOutput {
        let meta = match std::fs::metadata(&self.root) {
            Ok(m) => m,
            Err(e) => {
                return ToolOutput::error(format!("cannot search {}: {e}", self.root.display()))
            }
        };
        let mut out = Out::new();
        let mut matches = 0usize;
        let mut more = false;
        if meta.is_file() {
            self.file(&self.root, &mut out, &mut matches, &mut more);
        } else {
            for entry in walker(&self.root) {
                if self.cancel.is_cancelled() {
                    return ToolOutput::error("cancelled");
                }
                let Ok(entry) = entry else { continue };
                if !entry.file_type().is_some_and(|t| t.is_file()) {
                    continue;
                }
                if let Some(f) = &self.filter {
                    if !glob_matches(f, entry.path(), &self.root) {
                        continue;
                    }
                }
                self.file(entry.path(), &mut out, &mut matches, &mut more);
                if more || out.full {
                    break;
                }
            }
        }
        if matches == 0 {
            return ToolOutput::ok("No matches found");
        }
        let mut text = out.text;
        if more {
            text.push_str(&format!(
                "\n[Stopped at {} matches; there are more. Narrow the pattern or path, or raise limit.]",
                self.limit
            ));
        } else if out.full {
            text.push_str(&format!(
                "\n[Output truncated at {}KB. Narrow the pattern or path.]",
                MAX_BYTES / 1024
            ));
        }
        ToolOutput::ok(text)
    }

    /// Searches one file, adding its matches with their context. Sets `more` when a match past the limit is seen.
    fn file(&self, path: &Path, out: &mut Out, matches: &mut usize, more: &mut bool) {
        let Ok(mut f) = std::fs::File::open(path) else {
            return;
        };
        let mut probe = vec![0u8; BINARY_PROBE];
        let n = read_fully(&mut f, &mut probe);
        let Some(head) = probe.get(..n) else {
            return;
        };
        if head.contains(&0) {
            return;
        }
        let reader = BufReader::new(std::io::Cursor::new(head.to_vec()).chain(f));
        let name = shown(path, &self.cwd);
        let mut before: VecDeque<(usize, String)> = VecDeque::new();
        let mut after = 0usize;
        // Last line written for this file, to mark gaps between context groups.
        let mut last_written = 0usize;
        let mut buf = Vec::new();
        let mut reader = reader;
        let mut line_no = 0usize;
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            line_no += 1;
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim_end_matches(['\n', '\r']);
            if self.re.is_match(line) {
                if *matches >= self.limit {
                    *more = true;
                    return;
                }
                *matches += 1;
                let first = before.front().map_or(line_no, |(n, _)| *n);
                if last_written > 0
                    && first > last_written + 1
                    && self.context > 0
                    && !out.push("--")
                {
                    return;
                }
                for (n, l) in before.drain(..) {
                    if !out.push(&format!("{name}-{n}- {}", clip_line(&l))) {
                        return;
                    }
                }
                if !out.push(&format!("{name}:{line_no}: {}", clip_line(line))) {
                    return;
                }
                last_written = line_no;
                after = self.context;
            } else if after > 0 {
                after -= 1;
                if !out.push(&format!("{name}-{line_no}- {}", clip_line(line))) {
                    return;
                }
                last_written = line_no;
            } else if self.context > 0 {
                before.push_back((line_no, line.to_string()));
                if before.len() > self.context {
                    before.pop_front();
                }
            }
        }
    }
}

fn read_fully(f: &mut std::fs::File, buf: &mut [u8]) -> usize {
    let mut n = 0;
    while n < buf.len() {
        let Some(rest) = buf.get_mut(n..) else { break };
        match f.read(rest) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    n
}

pub struct FindTool;

#[async_trait::async_trait]
impl Tool for FindTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "find".into(),
            description: format!(
                "Search for files by glob pattern. Returns matching paths relative to the working directory, \
                 directories with a trailing '/'. Respects .gitignore. Output is truncated to {FIND_LIMIT} results (or \
                 the given limit) or {}KB.",
                MAX_BYTES / 1024
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "Glob pattern relative to the search directory, e.g. 'src/**/*.ts'. Without '/', e.g. '*.ts', it matches file names at any depth"},
                    "path": {"type": "string", "description": "Directory to search in (default: current directory)"},
                    "limit": {"type": "number", "description": "Maximum number of results (default: 1000)"}
                },
                "required": ["pattern"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Search
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        let pattern = str_arg(args, "pattern").unwrap_or("?");
        match str_arg(args, "path") {
            Some(p) if !p.trim().is_empty() => format!("Find {pattern} in {p}"),
            _ => format!("Find {pattern}"),
        }
    }
    fn locations(&self, args: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
        root_location(args, cwd)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(pattern) = str_arg(&args, "pattern").filter(|p| !p.trim().is_empty()) else {
            return ToolOutput::error("missing `pattern`");
        };
        let matcher = match glob(pattern) {
            Ok(m) => m,
            Err(e) => return ToolOutput::error(e),
        };
        let limit = num_arg(&args, "limit").unwrap_or(FIND_LIMIT).max(1);
        let root = root(&args, ctx);
        let cwd = ctx.cwd.clone();
        let cancel = ctx.cancel.clone();
        let found =
            tokio::task::spawn_blocking(move || find(&root, &cwd, &matcher, limit, &cancel)).await;
        match found {
            Ok(out) => out,
            Err(e) => ToolOutput::error(format!("search failed: {e}")),
        }
    }
}

fn find(
    root: &Path,
    cwd: &Path,
    matcher: &(GlobMatcher, bool),
    limit: usize,
    cancel: &CancellationToken,
) -> ToolOutput {
    if !root.is_dir() {
        return ToolOutput::error(format!("{} is not a directory", root.display()));
    }
    let mut out = Out::new();
    let mut count = 0usize;
    let mut more = false;
    for entry in walker(root) {
        if cancel.is_cancelled() {
            return ToolOutput::error("cancelled");
        }
        let Ok(entry) = entry else { continue };
        if entry.depth() == 0 || !glob_matches(matcher, entry.path(), root) {
            continue;
        }
        if count >= limit {
            more = true;
            break;
        }
        let dir = entry.file_type().is_some_and(|t| t.is_dir());
        let line = format!("{}{}", shown(entry.path(), cwd), if dir { "/" } else { "" });
        if !out.push(&line) {
            break;
        }
        count += 1;
    }
    if count == 0 {
        return ToolOutput::ok("No files found matching pattern");
    }
    let mut text = out.text;
    if more {
        text.push_str(&format!(
            "\n[Stopped at {limit} results; there are more. Narrow the pattern or raise limit.]"
        ));
    } else if out.full {
        text.push_str(&format!("\n[Output truncated at {}KB.]", MAX_BYTES / 1024));
    }
    ToolOutput::ok(text)
}

pub struct LsTool;

#[async_trait::async_trait]
impl Tool for LsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ls".into(),
            description: format!(
                "List directory contents. Returns entries sorted alphabetically, with '/' suffix for directories. \
                 Includes dotfiles. Output is truncated to {LS_LIMIT} entries (or the given limit) or {}KB.",
                MAX_BYTES / 1024
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Directory to list (default: current directory)"},
                    "limit": {"type": "number", "description": "Maximum number of entries to return (default: 500)"}
                }
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Search
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        match str_arg(args, "path") {
            Some(p) if !p.trim().is_empty() => format!("List {p}"),
            _ => "List .".into(),
        }
    }
    fn locations(&self, args: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
        root_location(args, cwd)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let dir = root(&args, ctx);
        let limit = num_arg(&args, "limit").unwrap_or(LS_LIMIT).max(1);
        match tokio::task::spawn_blocking(move || ls(&dir, limit)).await {
            Ok(out) => out,
            Err(e) => ToolOutput::error(format!("cannot list: {e}")),
        }
    }
}

fn ls(dir: &Path, limit: usize) -> ToolOutput {
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) => return ToolOutput::error(format!("cannot list {}: {e}", dir.display())),
    };
    let mut entries: Vec<String> = read
        .filter_map(Result::ok)
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // Follows links, so a link to a directory reads as one.
            if e.path().is_dir() {
                format!("{name}/")
            } else {
                name
            }
        })
        .collect();
    if entries.is_empty() {
        return ToolOutput::ok("(empty directory)");
    }
    entries.sort_by_key(|e| e.to_lowercase());
    let total = entries.len();
    let mut out = Out::new();
    let mut shown_n = 0;
    for e in entries.iter().take(limit) {
        if !out.push(e) {
            break;
        }
        shown_n += 1;
    }
    let mut text = out.text;
    if shown_n < total {
        text.push_str(&format!(
            "\n[{shown_n} of {total} entries shown. Raise limit, or use find to narrow.]"
        ));
    }
    ToolOutput::ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(cwd: &Path) -> ToolContext {
        ToolContext {
            sandbox: None,
            search: Default::default(),
            cwd: cwd.to_path_buf(),
            cancel: CancellationToken::new(),
            reaper: None,
            env: Vec::new(),
            image_input: false,
            pdf_input: false,
            jobs: Default::default(),
            model: None,
        }
    }

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::create_dir_all(p.join("src/inner")).unwrap();
        std::fs::create_dir_all(p.join("target")).unwrap();
        std::fs::create_dir_all(p.join(".git")).unwrap();
        std::fs::write(p.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(
            p.join("src/main.rs"),
            "fn main() {\n    let x = 1;\n    println!(\"Hello\");\n}\n",
        )
        .unwrap();
        std::fs::write(p.join("src/inner/lib.rs"), "pub fn hello() {}\n").unwrap();
        std::fs::write(p.join("target/out.rs"), "fn hello_built() {}\n").unwrap();
        std::fs::write(p.join(".git/config"), "hello\n").unwrap();
        std::fs::write(p.join(".env.example"), "HELLO=1\n").unwrap();
        std::fs::write(p.join("blob.bin"), b"hello\0world").unwrap();
        d
    }

    #[tokio::test]
    async fn grep_skips_ignored_and_binary_files_and_shows_context() {
        let d = tree();
        let c = ctx(d.path());
        let out = GrepTool
            .run(json!({"pattern": "hello", "ignoreCase": true}), &c)
            .await;
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(
            out.text,
            ".env.example:1: HELLO=1\nsrc/inner/lib.rs:1: pub fn hello() {}\nsrc/main.rs:3:     println!(\"Hello\");\n"
        );

        let out = GrepTool
            .run(
                json!({"pattern": "let x", "context": 1, "path": "src", "glob": "*.rs"}),
                &c,
            )
            .await;
        assert_eq!(
            out.text,
            "src/main.rs-1- fn main() {\nsrc/main.rs:2:     let x = 1;\nsrc/main.rs-3-     println!(\"Hello\");\n"
        );

        let out = GrepTool
            .run(json!({"pattern": "(", "literal": true}), &c)
            .await;
        assert!(out.text.contains("main.rs:1:"), "{}", out.text);
        assert!(GrepTool.run(json!({"pattern": "("}), &c).await.is_error);
        assert_eq!(
            GrepTool.run(json!({"pattern": "nowhere"}), &c).await.text,
            "No matches found"
        );
    }

    #[tokio::test]
    async fn grep_stops_at_the_limit_and_says_so() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("many.txt"), "x\n".repeat(10)).unwrap();
        let out = GrepTool
            .run(json!({"pattern": "x", "limit": 3}), &ctx(d.path()))
            .await;
        assert_eq!(
            out.text
                .lines()
                .filter(|l| l.starts_with("many.txt:"))
                .count(),
            3
        );
        assert!(out.text.contains("Stopped at 3 matches"), "{}", out.text);

        let out = GrepTool
            .run(json!({"pattern": "x", "limit": 10}), &ctx(d.path()))
            .await;
        assert!(!out.text.contains("Stopped"), "{}", out.text);
    }

    #[tokio::test]
    async fn find_matches_names_at_any_depth_or_whole_paths() {
        let d = tree();
        let c = ctx(d.path());
        let out = FindTool.run(json!({"pattern": "*.rs"}), &c).await;
        assert_eq!(out.text, "src/inner/lib.rs\nsrc/main.rs\n");
        let out = FindTool.run(json!({"pattern": "src/*.rs"}), &c).await;
        assert_eq!(out.text, "src/main.rs\n");
        let out = FindTool.run(json!({"pattern": "./src/**/*.rs"}), &c).await;
        assert_eq!(out.text, "src/inner/lib.rs\nsrc/main.rs\n");
        let out = FindTool.run(json!({"pattern": "inner"}), &c).await;
        assert_eq!(out.text, "src/inner/\n");
        let out = FindTool
            .run(json!({"pattern": "*.rs", "limit": 1}), &c)
            .await;
        assert!(out.text.contains("Stopped at 1 results"), "{}", out.text);
    }

    #[tokio::test]
    async fn ls_lists_everything_sorted_with_directories_marked() {
        let d = tree();
        let out = LsTool.run(json!({}), &ctx(d.path())).await;
        assert_eq!(
            out.text,
            ".env.example\n.git/\n.gitignore\nblob.bin\nsrc/\ntarget/\n"
        );
        let out = LsTool
            .run(json!({"path": "src", "limit": 1}), &ctx(d.path()))
            .await;
        assert_eq!(
            out.text,
            "inner/\n\n[1 of 2 entries shown. Raise limit, or use find to narrow.]"
        );
        assert!(
            LsTool
                .run(json!({"path": "nope"}), &ctx(d.path()))
                .await
                .is_error
        );
    }
}
