//! Built-in tools: shell, read_file, write_file, edit_file and update_plan.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use codezal_exec::{CommandSpec, Outcome};
use codezal_protocol::acp::{PlanEntry, ToolCallLocation, ToolKind};
use codezal_providers::ToolSpec;
use serde_json::{json, Value};

use crate::{FileDiff, Tool, ToolContext, ToolOutput};

pub fn all() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(Shell),
        Arc::new(ReadFile),
        Arc::new(WriteFile),
        Arc::new(EditFile),
        Arc::new(UpdatePlan),
    ]
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

/// Largest file read_file returns whole; longer files are cut and the model is told to page.
const READ_LIMIT_BYTES: usize = 256 * 1024;
const DEFAULT_READ_LINES: usize = 2000;
const MAX_TIMEOUT_MS: u64 = 600_000;

pub struct Shell;

#[async_trait::async_trait]
impl Tool for Shell {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "shell".into(),
            description: "Run a shell command (bash -c) in the working directory and return its combined stdout and \
                          stderr. Commands do not read stdin. Long output is shortened in the middle."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The command line to run."},
                    "description": {"type": "string", "description": "Five to ten words saying what the command does."},
                    "timeout_ms": {"type": "integer", "description": "Time limit in milliseconds (default 120000, at most 600000)."}
                },
                "required": ["command"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Execute
    }
    fn needs_permission(&self) -> bool {
        true
    }
    fn title(&self, args: &Value) -> String {
        str_arg(args, "description")
            .or_else(|| str_arg(args, "command"))
            .unwrap_or("shell")
            .chars()
            .take(200)
            .collect()
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(command) = str_arg(&args, "command").filter(|c| !c.trim().is_empty()) else {
            return ToolOutput::error("missing `command`");
        };
        let timeout = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .map(|ms| Duration::from_millis(ms.clamp(1000, MAX_TIMEOUT_MS)))
            .unwrap_or(codezal_exec::DEFAULT_TIMEOUT);
        let spec = CommandSpec {
            command,
            cwd: &ctx.cwd,
            env: ctx.env.clone(),
            timeout,
            max_output: codezal_exec::DEFAULT_MAX_OUTPUT,
        };
        match codezal_exec::run(spec, ctx.cancel.clone(), ctx.reaper.as_deref()).await {
            Err(e) => ToolOutput::error(format!("could not start the command: {e}")),
            Ok(out) => {
                let mut text = out.output.clone();
                let status = match out.outcome {
                    Outcome::Exited(0) => None,
                    Outcome::Exited(c) => Some(format!("exit code {c}")),
                    Outcome::Signalled(s) => Some(format!("killed by signal {s}")),
                    Outcome::TimedOut => Some(format!(
                        "timed out after {} ms and was killed",
                        timeout.as_millis()
                    )),
                    Outcome::Cancelled => Some("cancelled by the user".to_string()),
                };
                if let Some(s) = &status {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(&format!("[{s}]"));
                }
                if text.is_empty() {
                    text = "(no output)".into();
                }
                ToolOutput {
                    text,
                    is_error: !out.success(),
                    ..Default::default()
                }
            }
        }
    }
}

pub struct ReadFile;

#[async_trait::async_trait]
impl Tool for ReadFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read_file".into(),
            description: "Read a text file. Lines are numbered from 1. Use offset and limit to page through long files."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path, absolute or relative to the working directory."},
                    "offset": {"type": "integer", "description": "First line to return, from 1."},
                    "limit": {"type": "integer", "description": "Number of lines to return (default 2000)."}
                },
                "required": ["path"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        format!("Read {}", str_arg(args, "path").unwrap_or("?"))
    }
    fn locations(&self, args: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
        path_location(args, cwd)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(p) = str_arg(&args, "path") else {
            return ToolOutput::error("missing `path`");
        };
        let path = ctx.resolve(p);
        let bytes = match tokio::fs::read(&path).await {
            Ok(b) => b,
            Err(e) => return ToolOutput::error(format!("cannot read {}: {e}", path.display())),
        };
        if bytes.iter().take(8192).any(|&b| b == 0) {
            return ToolOutput::error(format!("{} looks like a binary file", path.display()));
        }
        let text = String::from_utf8_lossy(&bytes);
        let offset = args
            .get("offset")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as usize;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|l| l as usize)
            .unwrap_or(DEFAULT_READ_LINES)
            .max(1);
        let total = text.lines().count();
        let mut out = String::new();
        let mut shown = 0;
        for (i, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
            if out.len() + line.len() > READ_LIMIT_BYTES {
                break;
            }
            out.push_str(&format!("{:>6}\t{}\n", i + 1, line));
            shown += 1;
        }
        let last = offset - 1 + shown;
        if last < total {
            out.push_str(&format!(
                "[lines {offset}-{last} of {total}; read on with offset {}]\n",
                last + 1
            ));
        }
        if total == 0 {
            out = "(empty file)".into();
        } else if offset > total {
            out = format!("[the file has {total} lines; offset {offset} is past the end]");
        }
        ToolOutput {
            text: out,
            locations: vec![location(&path, Some(offset as u32))],
            ..Default::default()
        }
    }
}

pub struct WriteFile;

#[async_trait::async_trait]
impl Tool for WriteFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "write_file".into(),
            description:
                "Create or overwrite a file with the given content. Parent directories are created."
                    .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"}
                },
                "required": ["path", "content"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Edit
    }
    fn needs_permission(&self) -> bool {
        true
    }
    fn title(&self, args: &Value) -> String {
        format!("Write {}", str_arg(args, "path").unwrap_or("?"))
    }
    fn locations(&self, args: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
        path_location(args, cwd)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let (Some(p), Some(content)) = (str_arg(&args, "path"), str_arg(&args, "content")) else {
            return ToolOutput::error("`path` and `content` are required");
        };
        let path = ctx.resolve(p);
        let old = tokio::fs::read_to_string(&path).await.ok();
        if let Some(parent) = path.parent() {
            if let Err(e) = tokio::fs::create_dir_all(parent).await {
                return ToolOutput::error(format!("cannot create {}: {e}", parent.display()));
            }
        }
        if let Err(e) = tokio::fs::write(&path, content).await {
            return ToolOutput::error(format!("cannot write {}: {e}", path.display()));
        }
        ToolOutput {
            text: format!("Wrote {} ({} bytes).", path.display(), content.len()),
            diff: Some(FileDiff {
                path: path.display().to_string(),
                old_text: old,
                new_text: content.into(),
            }),
            locations: vec![location(&path, None)],
            ..Default::default()
        }
    }
}

pub struct EditFile;

#[async_trait::async_trait]
impl Tool for EditFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "edit_file".into(),
            description: "Replace exact text in a file. `old_text` must occur exactly once unless `replace_all` is \
                          true; include enough surrounding lines to make it unique."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "old_text": {"type": "string"},
                    "new_text": {"type": "string"},
                    "replace_all": {"type": "boolean"}
                },
                "required": ["path", "old_text", "new_text"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Edit
    }
    fn needs_permission(&self) -> bool {
        true
    }
    fn title(&self, args: &Value) -> String {
        format!("Edit {}", str_arg(args, "path").unwrap_or("?"))
    }
    fn locations(&self, args: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
        path_location(args, cwd)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let (Some(p), Some(old), Some(new)) = (
            str_arg(&args, "path"),
            str_arg(&args, "old_text"),
            str_arg(&args, "new_text"),
        ) else {
            return ToolOutput::error("`path`, `old_text` and `new_text` are required");
        };
        if old.is_empty() {
            return ToolOutput::error("`old_text` is empty; use write_file to create a file");
        }
        let path = ctx.resolve(p);
        let before = match tokio::fs::read_to_string(&path).await {
            Ok(t) => t,
            Err(e) => return ToolOutput::error(format!("cannot read {}: {e}", path.display())),
        };
        let count = before.matches(old).count();
        let replace_all = args
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if count == 0 {
            return ToolOutput::error(format!("`old_text` was not found in {}", path.display()));
        }
        if count > 1 && !replace_all {
            return ToolOutput::error(format!(
                "`old_text` occurs {count} times in {}; add context to make it unique or set replace_all",
                path.display()
            ));
        }
        let after = if replace_all {
            before.replace(old, new)
        } else {
            before.replacen(old, new, 1)
        };
        if let Err(e) = tokio::fs::write(&path, &after).await {
            return ToolOutput::error(format!("cannot write {}: {e}", path.display()));
        }
        let line = (before[..before.find(old).unwrap_or(0)]
            .matches('\n')
            .count()
            + 1) as u32;
        ToolOutput {
            text: format!(
                "Edited {} ({count} replacement{}).",
                path.display(),
                if count == 1 { "" } else { "s" }
            ),
            diff: Some(FileDiff {
                path: path.display().to_string(),
                old_text: Some(before),
                new_text: after,
            }),
            locations: vec![location(&path, Some(line))],
            ..Default::default()
        }
    }
}

pub struct UpdatePlan;

#[async_trait::async_trait]
impl Tool for UpdatePlan {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "update_plan".into(),
            description: "Keep a short task list for multi-step work. Send the whole list each time; mark one step \
                          in_progress while working on it and completed when done."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "content": {"type": "string"},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]}
                            },
                            "required": ["content", "status"]
                        }
                    }
                },
                "required": ["steps"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Think
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, _args: &Value) -> String {
        "Update plan".into()
    }
    async fn run(&self, args: Value, _ctx: &ToolContext) -> ToolOutput {
        let Some(steps) = args.get("steps").and_then(Value::as_array) else {
            return ToolOutput::error("missing `steps`");
        };
        let mut entries = Vec::new();
        for s in steps {
            let content = s
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let status = match s.get("status").and_then(Value::as_str) {
                Some(st @ ("pending" | "in_progress" | "completed")) => st.to_string(),
                _ => "pending".to_string(),
            };
            entries.push(PlanEntry {
                content,
                priority: "medium".into(),
                status,
            });
        }
        ToolOutput {
            text: "Plan updated.".into(),
            plan: Some(entries),
            ..Default::default()
        }
    }
}

fn location(path: &Path, line: Option<u32>) -> ToolCallLocation {
    ToolCallLocation {
        path: path.display().to_string(),
        line,
    }
}

fn path_location(args: &Value, cwd: &Path) -> Vec<ToolCallLocation> {
    match str_arg(args, "path") {
        Some(p) => {
            let p = Path::new(p);
            vec![location(
                &if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    cwd.join(p)
                },
                None,
            )]
        }
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_util::sync::CancellationToken;

    fn ctx(dir: &Path) -> ToolContext {
        ToolContext {
            cwd: dir.into(),
            cancel: CancellationToken::new(),
            reaper: None,
            env: vec![("PATH".into(), std::env::var("PATH").unwrap_or_default())],
        }
    }

    #[tokio::test]
    async fn write_read_edit_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let c = ctx(tmp.path());
        let w = WriteFile
            .run(
                json!({"path": "a/b.txt", "content": "one\ntwo\nthree\n"}),
                &c,
            )
            .await;
        assert!(!w.is_error, "{}", w.text);
        let r = ReadFile
            .run(json!({"path": "a/b.txt", "offset": 2, "limit": 1}), &c)
            .await;
        assert!(r.text.contains("     2\ttwo"), "{}", r.text);
        assert!(r.text.contains("offset 3"));
        let e = EditFile
            .run(
                json!({"path": "a/b.txt", "old_text": "two", "new_text": "2"}),
                &c,
            )
            .await;
        assert!(!e.is_error, "{}", e.text);
        assert_eq!(e.locations[0].line, Some(2));
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("a/b.txt")).unwrap(),
            "one\n2\nthree\n"
        );
        let dup = EditFile
            .run(
                json!({"path": "a/b.txt", "old_text": "e", "new_text": "E"}),
                &c,
            )
            .await;
        assert!(dup.is_error);
    }

    #[tokio::test]
    async fn shell_reports_exit_code() {
        let tmp = tempfile::tempdir().unwrap();
        let out = Shell
            .run(json!({"command": "echo hi; exit 3"}), &ctx(tmp.path()))
            .await;
        assert!(out.is_error);
        assert!(
            out.text.contains("hi") && out.text.contains("exit code 3"),
            "{}",
            out.text
        );
    }

    #[tokio::test]
    async fn plan_tool_returns_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let out = UpdatePlan
            .run(
                json!({"steps": [{"content": "a", "status": "in_progress"}]}),
                &ctx(tmp.path()),
            )
            .await;
        assert_eq!(out.plan.unwrap()[0].status, "in_progress");
    }
}
