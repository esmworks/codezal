//! Built-in tools: bash, read, edit, write and update_plan, plus the search tools in [`crate::search`].
//!
//! The first four are the whole of what a coding agent needs to work in a project; models know them well under
//! these names and argument shapes. update_plan adds nothing the model must use, but gives ACP clients a plan to
//! show.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use codezal_exec::{CommandSpec, Outcome};
use codezal_protocol::acp::{PlanEntry, ToolCallLocation, ToolKind};
use codezal_providers::ToolSpec;
use serde_json::{json, Value};

use crate::{resolve_path, Approval, FileDiff, Tool, ToolContext, ToolOutput};

pub fn all() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ReadTool),
        Arc::new(BashTool),
        Arc::new(EditTool),
        Arc::new(WriteTool),
        Arc::new(UpdatePlan),
        Arc::new(crate::search::GrepTool),
        Arc::new(crate::search::FindTool),
        Arc::new(crate::search::LsTool),
        Arc::new(crate::background::BashOutputTool),
        Arc::new(crate::background::BashKillTool),
        Arc::new(crate::fetch::WebFetchTool),
        Arc::new(crate::websearch::WebSearchTool),
    ]
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

/// Largest picture read sends: its base64 form stays under the 5 MB providers accept per image.
const MAX_IMAGE_BYTES: usize = 3_750_000;

/// The image type of a file's contents, from its first bytes, for the formats model APIs take.
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()) {
        Some("image/webp")
    } else {
        None
    }
}

/// A picture as the read tool returns it: attached for the model, or a note when it cannot be.
/// A picture for the model. The file is read only once it is known to be small enough to send.
async fn read_image(path: &Path, mime: &str, size: u64, ctx: &ToolContext) -> ToolOutput {
    use base64::Engine;
    let kb = size / 1024;
    if !ctx.image_input {
        return ToolOutput::ok(format!(
            "{} is an image ({mime}, {kb} KB). It is not shown because this model is set up without image input \
             (imageInput in the config).",
            path.display()
        ));
    }
    if size > MAX_IMAGE_BYTES as u64 {
        return ToolOutput::error(format!(
            "{} is an image of {kb} KB, more than the {} KB that can be sent. Make a smaller copy with bash (on \
             macOS: sips -Z 1568 <file> --out <copy>) and read that.",
            path.display(),
            MAX_IMAGE_BYTES / 1024
        ));
    }
    let bytes = match tokio::fs::read(path).await {
        Ok(b) => b,
        Err(e) => return ToolOutput::error(format!("cannot read {}: {e}", path.display())),
    };
    ToolOutput {
        text: format!("Read image file {} [{mime}]", path.display()),
        images: vec![codezal_providers::Part::Image {
            mime_type: mime.into(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        }],
        locations: vec![location(path, None)],
        ..Default::default()
    }
}

/// A PDF for the model, which reads it pages and all; a note when the model takes none.
async fn read_pdf(path: &Path, size: u64, ctx: &ToolContext) -> ToolOutput {
    use base64::Engine;
    use codezal_providers::documents::{pdf_pages, MAX_PDF_BYTES, MAX_PDF_PAGES, PDF_MIME};
    let kb = size / 1024;
    if !ctx.pdf_input {
        return ToolOutput::ok(format!(
            "{} is a PDF ({kb} KB). It is not shown because this model is not set up to read PDFs (pdfInput in \
             the config). Get its text with a command instead, such as pdftotext where it is installed.",
            path.display()
        ));
    }
    if size > MAX_PDF_BYTES {
        return ToolOutput::error(format!(
            "{} is a PDF of {kb} KB, more than the {} KB that can be sent. Get the pages needed into a smaller \
             PDF with a command, or their text (pdftotext -f <first> -l <last>), and read that.",
            path.display(),
            MAX_PDF_BYTES / 1024
        ));
    }
    let bytes = match tokio::fs::read(path).await {
        Ok(b) => b,
        Err(e) => return ToolOutput::error(format!("cannot read {}: {e}", path.display())),
    };
    let pages = pdf_pages(&bytes);
    if pages > MAX_PDF_PAGES {
        return ToolOutput::error(format!(
            "{} is a PDF of {pages} pages, more than the {MAX_PDF_PAGES} that can be sent. Get the pages needed \
             into a smaller PDF with a command, or their text (pdftotext -f <first> -l <last>), and read that.",
            path.display()
        ));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document.pdf".into());
    ToolOutput {
        text: format!("Read PDF file {} ({pages} pages, {kb} KB)", path.display()),
        images: vec![codezal_providers::Part::Document {
            mime_type: PDF_MIME.into(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
            name,
            pages,
        }],
        locations: vec![location(path, None)],
        ..Default::default()
    }
}

/// What a read or a command's output shows at most, whichever limit comes first.
pub const MAX_LINES: usize = 2000;
pub const MAX_BYTES: usize = codezal_exec::DEFAULT_MAX_OUTPUT;
const DEFAULT_TIMEOUT_SECS: u64 = 120;
const MAX_TIMEOUT_SECS: u64 = 600;

pub struct BashTool;

#[async_trait::async_trait]
impl Tool for BashTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "bash".into(),
            description: format!(
                "Execute a bash command in the current working directory. Returns stdout and stderr. Output is \
                 truncated to the last {MAX_LINES} lines or {}KB (whichever is hit first). If truncated, full output \
                 is saved to a temp file. Optionally provide a timeout in seconds (default {DEFAULT_TIMEOUT_SECS}, at \
                 most {MAX_TIMEOUT_SECS}). Commands get no stdin. For a command that runs long or does not end on \
                 its own (a dev server, a watcher, a long build), set run_in_background: it starts, the call \
                 returns its id at once, and you go on; read and wait on its output with bash_output, stop it with \
                 bash_kill. You are told when it ends; if your turn is over by then, a new turn may start to tell \
                 you. Do not end such a command with `&` instead. To read files \
                 or search them, use read, grep, find and ls instead of cat, sed, head, rg or find here; it runs \
                 in the working directory already, so a `cd` into it is not needed.",
                MAX_BYTES / 1024
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "Bash command to execute"},
                    "description": {"type": "string", "description": "What the command does, in a few words in the active voice and in the language you answer the user in, such as \"Showing the failed CI job's log\"; the user sees it above the command"},
                    "timeout": {"type": "number", "description": "Timeout in seconds (optional; not for a background command)"},
                    "run_in_background": {"type": "boolean", "description": "Run it in the background and return its id at once (optional)"}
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
        str_arg(args, "command")
            .and_then(|c| c.lines().find(|l| !l.trim().is_empty()))
            .unwrap_or("bash")
            .trim()
            .chars()
            .take(200)
            .collect()
    }
    fn approval(&self, args: &Value) -> Approval {
        str_arg(args, "command")
            .and_then(crate::command::split)
            .map_or(Approval::Once, Approval::Commands)
    }
    fn removals(&self, args: &Value) -> crate::removal::Removals {
        str_arg(args, "command")
            .map(crate::removal::removals)
            .unwrap_or_default()
    }
    fn command_words(&self, args: &Value) -> Vec<Vec<String>> {
        str_arg(args, "command")
            .map(crate::removal::words)
            .unwrap_or_default()
    }
    fn sends_out(&self, args: &Value) -> bool {
        str_arg(args, "command").is_some_and(crate::sending::sends_out)
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(command) = str_arg(&args, "command").filter(|c| !c.trim().is_empty()) else {
            return ToolOutput::error("missing `command`");
        };
        if args.get("run_in_background").and_then(Value::as_bool) == Some(true) {
            return match ctx
                .jobs
                .start_in(
                    command,
                    &ctx.cwd,
                    &ctx.env,
                    ctx.reaper.clone(),
                    ctx.sandbox.as_deref(),
                )
            {
                Ok((id, path)) => ToolOutput::ok(format!(
                    "Started in the background as {id}. Its output goes to {}. Read it with bash_output \
                     (id: {id}); stop it with bash_kill.",
                    path.display()
                )),
                Err(e) => ToolOutput::error(format!("could not start the command: {e}")),
            };
        }
        let secs = args
            .get("timeout")
            .and_then(Value::as_f64)
            .filter(|t| *t > 0.0)
            .map(|t| t.clamp(1.0, MAX_TIMEOUT_SECS as f64))
            .unwrap_or(DEFAULT_TIMEOUT_SECS as f64);
        let timeout = Duration::from_secs_f64(secs);
        let spec = CommandSpec {
            command,
            cwd: &ctx.cwd,
            env: ctx.env.clone(),
            timeout,
            max_output: MAX_BYTES,
            sandbox: ctx.sandbox.as_deref(),
        };
        match codezal_exec::run(spec, ctx.cancel.clone(), ctx.reaper.as_deref()).await {
            Err(e) => ToolOutput::error(format!("could not start the command: {e}")),
            Ok(out) => {
                let mut text = shown_output(&out);
                let status = match out.outcome {
                    Outcome::Exited(0) => None,
                    Outcome::Exited(c) => Some(format!("exit code {c}")),
                    Outcome::Signalled(s) => Some(format!("killed by signal {s}")),
                    Outcome::TimedOut => Some(format!("timed out after {secs} s and was killed")),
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

/// The end of a command's output, at most [`MAX_LINES`] lines, with a note saying what was left out and where
/// the whole is.
fn shown_output(out: &codezal_exec::CommandOutput) -> String {
    let lines: Vec<&str> = out.output.lines().collect();
    let keep = lines.len().min(MAX_LINES);
    if !out.truncated && keep == lines.len() {
        return out.output.clone();
    }
    let mut text = lines
        .iter()
        .skip(lines.len() - keep)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let total = out.total_lines.max(lines.len());
    // Output cut only for its line count is still whole in memory.
    let saved = out
        .full_output
        .clone()
        .unwrap_or_else(|| codezal_exec::save_output(&out.output));
    let where_ = match saved {
        Ok(path) => format!("Full output: {}", path.display()),
        Err(e) => format!("Could not save the full output: {e}"),
    };
    text.push_str(&format!(
        "\n\n[Showing lines {}-{total} of {total}. {where_}]",
        total - keep + 1
    ));
    text
}

pub struct ReadTool;

#[async_trait::async_trait]
impl Tool for ReadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read".into(),
            description: format!(
                "Read the contents of a file. Supports text files, images (png, jpg, gif, webp) and PDFs. Images \
                 and PDFs are sent as attachments, a PDF whole: offset and limit do not apply to it. For text files, output is truncated to {MAX_LINES} lines or {}KB \
                 (whichever is hit first). Use offset/limit for large files. When you need the full file, continue \
                 with offset until complete.",
                MAX_BYTES / 1024
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Path to the file to read (relative or absolute)"},
                    "offset": {"type": "number", "description": "Line number to start reading from (1-indexed)"},
                    "limit": {"type": "number", "description": "Maximum number of lines to read"}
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
        let offset = args
            .get("offset")
            .and_then(Value::as_f64)
            .map(|o| o.max(1.0) as usize)
            .unwrap_or(1);
        let limit = args
            .get("limit")
            .and_then(Value::as_f64)
            .map(|l| l.max(1.0) as usize)
            .unwrap_or(MAX_LINES)
            .min(MAX_LINES);
        let file = path.clone();
        let read = tokio::task::spawn_blocking(move || read_text(&file, offset, limit)).await;
        let out = match read {
            Ok(Ok(Read::Text(t))) => t,
            Ok(Ok(Read::Image(mime, size))) => return read_image(&path, mime, size, ctx).await,
            Ok(Ok(Read::Pdf(size))) => return read_pdf(&path, size, ctx).await,
            Ok(Ok(Read::Binary)) => {
                return ToolOutput::error(format!("{} looks like a binary file", path.display()))
            }
            Ok(Err(e)) => return ToolOutput::error(format!("cannot read {}: {e}", path.display())),
            Err(e) => return ToolOutput::error(format!("cannot read {}: {e}", path.display())),
        };
        ToolOutput {
            text: out,
            locations: vec![location(&path, Some(offset as u32))],
            ..Default::default()
        }
    }
}

/// Lines from `offset` (1-indexed), at most `limit` of them and [`MAX_BYTES`], with a note on how to go on.
enum Read {
    Text(String),
    Image(&'static str, u64),
    Pdf(u64),
    Binary,
}

/// The lines a read returns, from `offset` (1-based), at most `limit` of them and MAX_BYTES in all. The file is
/// scanned in pieces and only the lines returned are kept, so a large file or log, or one enormous line, does
/// not have to fit in memory; the rest is only counted.
fn read_text(path: &Path, offset: usize, limit: usize) -> std::io::Result<Read> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)?;
    let mut chunk = vec![0u8; 64 * 1024];
    let mut first = true;
    let mut out = String::new();
    // The line being read (1-based), its bytes while it is one to return, and its full length.
    let mut line_no = 1usize;
    let mut line: Vec<u8> = Vec::new();
    let mut line_len = 0usize;
    let mut last = offset - 1;
    let mut collecting = true;
    let mut too_long = None;
    let mut finish = |line_no: usize,
                      line: &mut Vec<u8>,
                      line_len: usize,
                      out: &mut String,
                      last: &mut usize,
                      collecting: &mut bool| {
        if *collecting && line_no >= offset {
            if line_no >= offset + limit {
                *collecting = false;
            } else if out.is_empty() && line_len > MAX_BYTES {
                too_long = Some(line_len);
                *collecting = false;
            } else if !out.is_empty() && out.len() + line_len + 1 > MAX_BYTES {
                *collecting = false;
            } else {
                let text = String::from_utf8_lossy(line);
                out.push_str(text.strip_suffix('\r').unwrap_or(&text));
                out.push('\n');
                *last = line_no;
            }
        }
        line.clear();
    };
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let Some(bytes) = chunk.get(..n) else { break };
        if first {
            first = false;
            if let Some(mime) = image_type(bytes) {
                return Ok(Read::Image(mime, file.metadata()?.len()));
            }
            if bytes.starts_with(b"%PDF-") {
                return Ok(Read::Pdf(file.metadata()?.len()));
            }
            if bytes.iter().take(8192).any(|&b| b == 0) {
                return Ok(Read::Binary);
            }
        }
        let mut rest = bytes;
        loop {
            let newline_at = rest.iter().position(|&b| b == b'\n');
            let newline = newline_at.is_some();
            let Some((piece, tail)) = rest.split_at_checked(newline_at.unwrap_or(rest.len()))
            else {
                break;
            };
            if collecting && line_no >= offset && line.len() <= MAX_BYTES {
                let room = MAX_BYTES + 1 - line.len();
                line.extend(piece.iter().take(room));
            }
            line_len += piece.len();
            if !newline {
                break;
            }
            finish(
                line_no,
                &mut line,
                line_len,
                &mut out,
                &mut last,
                &mut collecting,
            );
            line_no += 1;
            line_len = 0;
            // `tail` starts with the newline, so there is always something to skip.
            rest = tail.get(1..).unwrap_or_default();
        }
    }
    let total = if line_len > 0 {
        finish(
            line_no,
            &mut line,
            line_len,
            &mut out,
            &mut last,
            &mut collecting,
        );
        line_no
    } else {
        line_no - 1
    };
    if total == 0 {
        return Ok(Read::Text("(empty file)".into()));
    }
    if offset > total {
        return Ok(Read::Text(format!(
            "[The file has {total} lines; offset {offset} is past the end.]"
        )));
    }
    if let Some(len) = too_long {
        return Ok(Read::Text(format!(
            "[Line {offset} is {}KB, more than the {}KB a read returns. Use bash to look at part of it, e.g. \
             `sed -n '{offset}p' <file> | cut -c1-2000`.]",
            len / 1024,
            MAX_BYTES / 1024
        )));
    }
    if last < total {
        out.push_str(&format!(
            "\n[Showing lines {offset}-{last} of {total}. Use offset={} to continue.]",
            last + 1
        ));
    }
    Ok(Read::Text(out))
}

pub struct WriteTool;

#[async_trait::async_trait]
impl Tool for WriteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "write".into(),
            description: "Write content to a file. Creates the file if it doesn't exist, overwrites if it does. \
                          Automatically creates parent directories."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Path to the file to write (relative or absolute)"},
                    "content": {"type": "string", "description": "Content to write to the file"}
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
    async fn preview(&self, args: &Value, cwd: &Path) -> Option<FileDiff> {
        let path = resolve_path(cwd, str_arg(args, "path")?);
        Some(FileDiff {
            path: path.display().to_string(),
            old_text: tokio::fs::read_to_string(&path).await.ok(),
            new_text: str_arg(args, "content")?.into(),
        })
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

pub struct EditTool;

/// One replacement of an edit call.
struct Replacement {
    old: String,
    new: String,
}

/// The replacements an edit call asks for: `edits[]`, or a single `oldText`/`newText` pair, which some models
/// send instead.
fn replacements(args: &Value) -> Result<Vec<Replacement>, String> {
    let pair = |v: &Value| -> Option<Replacement> {
        Some(Replacement {
            old: str_arg(v, "oldText")?.to_string(),
            new: str_arg(v, "newText")?.to_string(),
        })
    };
    let list: Vec<Replacement> = match args.get("edits") {
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(i, v)| pair(v).ok_or(format!("edits[{i}] needs `oldText` and `newText`")))
            .collect::<Result<_, _>>()?,
        _ => pair(args).into_iter().collect(),
    };
    if list.is_empty() {
        return Err("`edits` must hold at least one {oldText, newText} pair".into());
    }
    if let Some(i) = list.iter().position(|r| r.old.is_empty()) {
        return Err(format!(
            "edits[{i}].oldText is empty; use write to create or replace a whole file"
        ));
    }
    Ok(list)
}

/// Applies `edits` to `content`, each matched against the original: every `old` must occur exactly once and
/// no two may overlap. Returns the new content and the byte offset of the first change.
fn apply_edits(
    content: &str,
    edits: &[Replacement],
    path: &Path,
) -> Result<(String, usize), String> {
    let name = |i: usize| {
        if edits.len() == 1 {
            "the text".to_string()
        } else {
            format!("edits[{i}]")
        }
    };
    let mut found: Vec<(usize, usize, &str, usize)> = Vec::new();
    for (i, e) in edits.iter().enumerate() {
        let mut at = content.match_indices(e.old.as_str()).map(|(p, _)| p);
        let Some(pos) = at.next() else {
            return Err(format!(
                "Could not find {} in {}. The oldText must match exactly, including whitespace.",
                name(i),
                path.display()
            ));
        };
        let more = at.count();
        if more > 0 {
            return Err(format!(
                "Found {} occurrences of {} in {}. Each oldText must be unique; add more context.",
                more + 1,
                name(i),
                path.display()
            ));
        }
        found.push((pos, i, e.new.as_str(), e.old.len()));
    }
    found.sort();
    for w in found.windows(2) {
        let &[(a, ai, _, a_len), (b, bi, _, _)] = w else {
            continue;
        };
        if a + a_len > b {
            return Err(format!(
                "edits[{ai}] and edits[{bi}] overlap in {}. Merge them into one edit or target disjoint regions.",
                path.display()
            ));
        }
    }
    let mut out = String::with_capacity(content.len());
    let mut cursor = 0;
    let out_of_range = || format!("the edits do not fit the text of {}", path.display());
    for &(pos, _, new, old_len) in &found {
        out.push_str(content.get(cursor..pos).ok_or_else(out_of_range)?);
        out.push_str(new);
        cursor = pos + old_len;
    }
    out.push_str(content.get(cursor..).ok_or_else(out_of_range)?);
    let first = found.first().ok_or("no edits were given")?.0;
    Ok((out, first))
}

/// [`apply_edits`], and in a CRLF file, as models write LF, matched and replaced in its LF form with the CRLFs
/// put back.
fn edited(before: &str, edits: &[Replacement], path: &Path) -> Result<(String, usize), String> {
    match apply_edits(before, edits, path) {
        Ok(r) => Ok(r),
        Err(e) if before.contains("\r\n") => {
            let lf = |t: &str| t.replace("\r\n", "\n");
            let edits: Vec<Replacement> = edits
                .iter()
                .map(|r| Replacement {
                    old: lf(&r.old),
                    new: lf(&r.new),
                })
                .collect();
            apply_edits(&lf(before), &edits, path)
                .map(|(after, at)| (after.replace('\n', "\r\n"), at))
                .map_err(|_| e)
        }
        Err(e) => Err(e),
    }
}

#[async_trait::async_trait]
impl Tool for EditTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "edit".into(),
            description: "Edit a single file using exact text replacement. Every edits[].oldText must match a \
                          unique, non-overlapping region of the original file. If two changes affect the same block \
                          or nearby lines, merge them into one edit instead of emitting overlapping edits. Do not \
                          include large unchanged regions just to connect distant changes."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Path to the file to edit (relative or absolute)"},
                    "edits": {
                        "type": "array",
                        "description": "One or more targeted replacements. Each edit is matched against the original file, not incrementally. Do not include overlapping or nested edits. If two changes touch the same block or nearby lines, merge them into one edit instead.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "oldText": {"type": "string", "description": "Exact text for one targeted replacement. It must be unique in the original file and must not overlap with any other edits[].oldText in the same call."},
                                "newText": {"type": "string", "description": "Replacement text for this targeted edit."}
                            },
                            "required": ["oldText", "newText"]
                        }
                    }
                },
                "required": ["path", "edits"]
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
    async fn preview(&self, args: &Value, cwd: &Path) -> Option<FileDiff> {
        let path = resolve_path(cwd, str_arg(args, "path")?);
        let edits = replacements(args).ok()?;
        let before = tokio::fs::read_to_string(&path).await.ok()?;
        let (after, _) = edited(&before, &edits, &path).ok()?;
        Some(FileDiff {
            path: path.display().to_string(),
            old_text: Some(before),
            new_text: after,
        })
    }
    async fn run(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(p) = str_arg(&args, "path") else {
            return ToolOutput::error("missing `path`");
        };
        let edits = match replacements(&args) {
            Ok(e) => e,
            Err(e) => return ToolOutput::error(e),
        };
        let path = ctx.resolve(p);
        let before = match tokio::fs::read_to_string(&path).await {
            Ok(t) => t,
            Err(e) => return ToolOutput::error(format!("cannot read {}: {e}", path.display())),
        };
        let (after, first) = match edited(&before, &edits, &path) {
            Ok(r) => r,
            Err(e) => return ToolOutput::error(e),
        };
        if let Err(e) = tokio::fs::write(&path, &after).await {
            return ToolOutput::error(format!("cannot write {}: {e}", path.display()));
        }
        let first = first.min(before.len());
        let line = (before
            .as_bytes()
            .iter()
            .take(first)
            .filter(|&&b| b == b'\n')
            .count()
            + 1) as u32;
        ToolOutput {
            text: format!(
                "Edited {} ({} replacement{}).",
                path.display(),
                edits.len(),
                if edits.len() == 1 { "" } else { "s" }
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
            description: "Keep a short task list for multi-step work; the user follows your progress on it. Send \
                          the whole list each time. Keep exactly one step in_progress while you work. As soon as a \
                          step is done, send the list again with it completed and the next one in_progress, before \
                          you start that next step: never mark several steps completed at once at the end. Add a \
                          step you find on the way; when the plan changes, send the new list."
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
        Some(p) => vec![location(&crate::resolve_path(cwd, p), None)],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_util::sync::CancellationToken;

    fn ctx(dir: &Path) -> ToolContext {
        ToolContext {
            sandbox: None,
            search: Default::default(),
            cwd: dir.into(),
            cancel: CancellationToken::new(),
            reaper: None,
            env: vec![("PATH".into(), std::env::var("PATH").unwrap_or_default())],
            image_input: true,
            pdf_input: true,
            jobs: Default::default(),
            model: None,
        }
    }

    #[tokio::test]
    async fn write_read_edit_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let c = ctx(tmp.path());
        let w = WriteTool
            .run(
                json!({"path": "a/b.txt", "content": "one\ntwo\nthree\n"}),
                &c,
            )
            .await;
        assert!(!w.is_error, "{}", w.text);
        let r = ReadTool
            .run(json!({"path": "a/b.txt", "offset": 2, "limit": 1}), &c)
            .await;
        assert_eq!(
            r.text,
            "two\n\n[Showing lines 2-2 of 3. Use offset=3 to continue.]"
        );
        let whole = ReadTool.run(json!({"path": "a/b.txt"}), &c).await;
        assert_eq!(whole.text, "one\ntwo\nthree\n");
        let e = EditTool
            .run(
                json!({"path": "a/b.txt", "edits": [
                    {"oldText": "three", "newText": "3"},
                    {"oldText": "two", "newText": "2"}
                ]}),
                &c,
            )
            .await;
        assert!(!e.is_error, "{}", e.text);
        assert_eq!(e.locations[0].line, Some(2));
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("a/b.txt")).unwrap(),
            "one\n2\n3\n"
        );
        let single = EditTool
            .run(
                json!({"path": "a/b.txt", "oldText": "one", "newText": "1"}),
                &c,
            )
            .await;
        assert!(!single.is_error, "{}", single.text);
        let dup = EditTool
            .run(
                json!({"path": "a/b.txt", "edits": [{"oldText": "\n", "newText": ""}]}),
                &c,
            )
            .await;
        assert!(
            dup.is_error && dup.text.contains("occurrences"),
            "{}",
            dup.text
        );
        let overlap = EditTool
            .run(
                json!({"path": "a/b.txt", "edits": [
                    {"oldText": "1\n2", "newText": "x"},
                    {"oldText": "2\n3", "newText": "y"}
                ]}),
                &c,
            )
            .await;
        assert!(overlap.is_error && overlap.text.contains("overlap"));
        let missing = EditTool
            .run(
                json!({"path": "a/b.txt", "edits": [{"oldText": "zzz", "newText": ""}]}),
                &c,
            )
            .await;
        assert!(missing.is_error && missing.text.contains("Could not find"));
    }

    #[tokio::test]
    async fn large_files_are_paged_without_reading_them_whole() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path());
        let body: String = (1..=200_000).map(|i| format!("line {i}\r\n")).collect();
        std::fs::write(dir.path().join("big.log"), &body).unwrap();
        let out = ReadTool.run(json!({"path": "big.log"}), &c).await;
        assert!(
            out.text.starts_with("line 1\nline 2\n"),
            "{}",
            &out.text[..40]
        );
        assert!(
            out.text
                .ends_with("[Showing lines 1-2000 of 200000. Use offset=2001 to continue.]"),
            "{}",
            &out.text[out.text.len() - 80..]
        );
        let out = ReadTool
            .run(json!({"path": "big.log", "offset": 199_999}), &c)
            .await;
        assert_eq!(out.text, "line 199999\nline 200000\n");
        let out = ReadTool
            .run(json!({"path": "big.log", "offset": 300_000}), &c)
            .await;
        assert!(out.text.contains("has 200000 lines"), "{}", out.text);

        // One line of 5 MB: refused with its size, the next line still readable.
        let huge = format!("{}\nshort\n", "x".repeat(5 * 1024 * 1024));
        std::fs::write(dir.path().join("one.txt"), huge).unwrap();
        let out = ReadTool.run(json!({"path": "one.txt"}), &c).await;
        assert!(out.text.contains("Line 1 is 5120KB"), "{}", out.text);
        let out = ReadTool
            .run(json!({"path": "one.txt", "offset": 2}), &c)
            .await;
        assert_eq!(out.text, "short\n");

        // No trailing newline, empty file.
        std::fs::write(dir.path().join("t.txt"), "a\n\nb").unwrap();
        let out = ReadTool.run(json!({"path": "t.txt"}), &c).await;
        assert_eq!(out.text, "a\n\nb\n");
        std::fs::write(dir.path().join("e.txt"), "").unwrap();
        let out = ReadTool.run(json!({"path": "e.txt"}), &c).await;
        assert_eq!(out.text, "(empty file)");
    }

    #[tokio::test]
    async fn edits_keep_crlf_line_endings() {
        let tmp = tempfile::tempdir().unwrap();
        let c = ctx(tmp.path());
        std::fs::write(tmp.path().join("w.txt"), "a\r\nb\r\nc\r\n").unwrap();
        let e = EditTool
            .run(
                json!({"path": "w.txt", "edits": [{"oldText": "a\nb", "newText": "a\nB\nb"}]}),
                &c,
            )
            .await;
        assert!(!e.is_error, "{}", e.text);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("w.txt")).unwrap(),
            "a\r\nB\r\nb\r\nc\r\n"
        );
    }

    #[tokio::test]
    async fn an_edit_shows_the_change_it_would_make_and_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("w.txt"), "a\r\nb\r\n").unwrap();
        let edit = json!({"path": "w.txt", "edits": [{"oldText": "a\nb", "newText": "a\nB"}]});
        let d = EditTool.preview(&edit, tmp.path()).await.unwrap();
        assert_eq!(d.old_text.as_deref(), Some("a\r\nb\r\n"));
        assert_eq!(d.new_text, "a\r\nB\r\n");
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("w.txt")).unwrap(),
            "a\r\nb\r\n"
        );
        // An edit that would fail shows nothing; the call says why when it runs.
        let missing = json!({"path": "w.txt", "edits": [{"oldText": "zz", "newText": "y"}]});
        assert!(EditTool.preview(&missing, tmp.path()).await.is_none());
        // A write shows the file it replaces, or none for a new file.
        let new = json!({"path": "n.txt", "content": "x"});
        let d = WriteTool.preview(&new, tmp.path()).await.unwrap();
        assert_eq!((d.old_text, d.new_text.as_str()), (None, "x"));
        assert!(!tmp.path().join("n.txt").exists());
    }

    #[tokio::test]
    async fn bash_reports_exit_code_and_takes_seconds() {
        let tmp = tempfile::tempdir().unwrap();
        let out = BashTool
            .run(json!({"command": "echo hi; exit 3"}), &ctx(tmp.path()))
            .await;
        assert!(out.is_error);
        assert!(
            out.text.contains("hi") && out.text.contains("exit code 3"),
            "{}",
            out.text
        );
        let slow = BashTool
            .run(
                json!({"command": "sleep 5", "timeout": 1}),
                &ctx(tmp.path()),
            )
            .await;
        assert!(slow.text.contains("timed out after 1 s"), "{}", slow.text);
    }

    #[tokio::test]
    async fn long_command_output_shows_the_end_and_where_the_rest_is() {
        let tmp = tempfile::tempdir().unwrap();
        let out = BashTool
            .run(json!({"command": "seq 1 5000"}), &ctx(tmp.path()))
            .await;
        assert!(!out.is_error);
        assert!(
            out.text
                .contains("\n5000\n\n[Showing lines 3001-5000 of 5000. Full output: "),
            "{}",
            &out.text[out.text.len() - 200..]
        );
        assert!(!out.text.contains("\n3000\n"));
        let path = out
            .text
            .rsplit("Full output: ")
            .next()
            .unwrap()
            .trim_end_matches(']');
        let full = std::fs::read_to_string(path).unwrap();
        assert!(full.starts_with("1\n2\n") && full.ends_with("5000\n"));
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn pictures_are_attached_unless_the_model_takes_no_images() {
        let tmp = tempfile::tempdir().unwrap();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        std::fs::write(tmp.path().join("p.png"), png).unwrap();
        let mut c = ctx(tmp.path());
        let out = ReadTool.run(json!({"path": "p.png"}), &c).await;
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.contains("[image/png]"));
        assert!(
            matches!(&out.images[..], [codezal_providers::Part::Image { mime_type, .. }] if mime_type == "image/png")
        );
        c.image_input = false;
        let out = ReadTool.run(json!({"path": "p.png"}), &c).await;
        assert!(out.images.is_empty() && out.text.contains("imageInput"));
    }

    #[tokio::test]
    async fn pdfs_are_attached_unless_the_model_takes_none() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("spec.pdf"),
            b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n",
        )
        .unwrap();
        let mut c = ctx(tmp.path());
        let out = ReadTool
            .run(json!({"path": "spec.pdf", "offset": 3}), &c)
            .await;
        assert!(!out.is_error, "{}", out.text);
        assert!(matches!(
            &out.images[..],
            [codezal_providers::Part::Document { mime_type, name, .. }]
                if mime_type == "application/pdf" && name == "spec.pdf"
        ));
        c.pdf_input = false;
        let out = ReadTool.run(json!({"path": "spec.pdf"}), &c).await;
        assert!(!out.is_error && out.images.is_empty() && out.text.contains("pdfInput"));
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
