//! Shadow reviews: a second look at what the model just changed, by a read-only agent working out of sight beside
//! the session. `_codezal/session/review` reviews the files the session's last turns wrote or edited and gives
//! its findings; `_codezal/session/reviews` gives the last review of a session again, with what the person said of
//! each finding, which `_codezal/review/verdict` records. Reviews are kept in `reviews.jsonl` in the agent's home,
//! one line per review or verdict, so writers never rewrite each other's lines.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use codezal_protocol::{RpcError, SessionIdParams};
use codezal_providers::{Item, Part};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{parse, session};
use crate::Engine;

/// Turns looked back over, and files reviewed at most: the latest changed.
const TURNS: usize = 5;
const MAX_FILES: usize = 10;
/// What the reviewer is shown of the calls that made the changes, per call and in all.
const MAX_CALL_BYTES: usize = 3_000;
const MAX_CALLS_BYTES: usize = 20_000;
const MAX_FINDINGS: usize = 10;
/// Model calls the reviewer gets.
const STEPS: u32 = 25;
const CLASSES: [&str; 3] = ["bug", "risk", "nit"];
const VERDICTS: [&str; 2] = ["real", "falsePositive"];

/// Sessions being reviewed now: one review of a session at a time.
static RUNNING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    #[serde(default)]
    pub id: String,
    pub class: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(default)]
    pub evidence: String,
    /// What the person said of it: `real` or `falsePositive`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub id: String,
    /// When it ended, in milliseconds since the epoch.
    pub at: u64,
    pub files: Vec<String>,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Line {
    Review {
        session: String,
        review: Review,
    },
    #[serde(rename_all = "camelCase")]
    Verdict {
        session: String,
        finding: String,
        verdict: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerdictParams {
    session_id: String,
    finding_id: String,
    verdict: String,
}

fn file(engine: &Engine) -> PathBuf {
    engine.home().join("reviews.jsonl")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `_codezal/session/review`: `{sessionId}` gives `{review}`, the review of the files the last turns changed, or
/// `null` when they changed none.
pub(super) async fn start(engine: &Arc<Engine>, params: Value) -> Result<Value, RpcError> {
    let p: SessionIdParams = parse(params)?;
    let s = session(engine, &p.session_id)?;
    if s.parent.is_some() {
        return Err(RpcError::invalid_request(
            "a subagent's session is not reviewed",
        ));
    }
    let items = s.state.lock().await.items.clone();
    let recent = recent(&items);
    let files = changed(recent, &s.cwd);
    if files.is_empty() {
        return Ok(json!({ "review": null }));
    }
    if !claim(&s.id) {
        return Err(RpcError::invalid_request(
            "this session is being reviewed already",
        ));
    }
    let prompt = prompt(recent, &files, &s.cwd);
    let answer = s.run_hidden(engine, "Shadow review", prompt, STEPS).await;
    release(&s.id);
    let answer = answer.map_err(|e| RpcError::internal(format!("the review failed: {e}")))?;
    // Only an empty list says nothing was found: an answer without one is a review that did not finish.
    let findings = findings(&answer).ok_or_else(|| {
        RpcError::internal("the review failed: the reviewer gave no list of findings")
    })?;
    let review = Review {
        id: uuid::Uuid::new_v4().to_string(),
        at: now_ms(),
        files,
        findings,
    };
    keep(
        &file(engine),
        &Line::Review {
            session: s.id.clone(),
            review: review.clone(),
        },
    )
    .map_err(|e| RpcError::internal(format!("cannot keep the review: {e}")))?;
    Ok(json!({ "review": review }))
}

/// `_codezal/session/reviews`: `{sessionId}` gives `{review}`, the session's last review with the person's
/// verdicts, or `null`.
pub(super) fn last(engine: &Engine, params: Value) -> Result<Value, RpcError> {
    let p: SessionIdParams = parse(params)?;
    let text = std::fs::read_to_string(file(engine)).unwrap_or_default();
    Ok(json!({ "review": last_of(&text, &p.session_id) }))
}

/// `_codezal/review/verdict`: `{sessionId, findingId, verdict}` records whether a finding was real.
pub(super) fn verdict(engine: &Engine, params: Value) -> Result<Value, RpcError> {
    let p: VerdictParams = parse(params)?;
    if !VERDICTS.contains(&p.verdict.as_str()) {
        return Err(RpcError::invalid_params(format!(
            "the verdict is one of: {}",
            VERDICTS.join(", ")
        )));
    }
    keep(
        &file(engine),
        &Line::Verdict {
            session: p.session_id,
            finding: p.finding_id,
            verdict: p.verdict,
        },
    )
    .map_err(|e| RpcError::internal(format!("cannot keep the verdict: {e}")))?;
    Ok(json!({}))
}

fn claim(id: &str) -> bool {
    let Ok(mut running) = RUNNING.lock() else {
        return false;
    };
    running
        .get_or_insert_with(HashSet::new)
        .insert(id.to_string())
}

fn release(id: &str) {
    if let Ok(mut running) = RUNNING.lock() {
        if let Some(r) = running.as_mut() {
            r.remove(id);
        }
    }
}

fn keep(path: &Path, line: &Line) -> std::io::Result<()> {
    let mut text = serde_json::to_string(line)?;
    text.push('\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    // One write per line, so lines from two writers do not interleave.
    f.write_all(text.as_bytes())
}

fn last_of(text: &str, session: &str) -> Option<Review> {
    let mut review: Option<Review> = None;
    for line in text.lines() {
        match serde_json::from_str::<Line>(line) {
            Ok(Line::Review {
                session: s,
                review: r,
            }) if s == session => review = Some(r),
            Ok(Line::Verdict {
                session: s,
                finding,
                verdict,
            }) if s == session => {
                if let Some(f) = review
                    .as_mut()
                    .and_then(|r| r.findings.iter_mut().find(|f| f.id == finding))
                {
                    f.verdict = Some(verdict);
                }
            }
            _ => {}
        }
    }
    review
}

fn user_text(item: &Item) -> Option<String> {
    let Item::User { content, .. } = item else {
        return None;
    };
    let text: Vec<&str> = content
        .iter()
        .filter_map(|p| match p {
            Part::Text { text } => Some(text.as_str()),
            Part::Image { .. } | Part::Document { .. } => None,
        })
        .collect();
    Some(text.join("\n"))
}

/// The items of the last turns the person started: from their fifth message from the end.
fn recent(items: &[Item]) -> &[Item] {
    let starts: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| user_text(i).is_some_and(|t| !crate::session::wake::is_news(&t)))
        .map(|(n, _)| n)
        .collect();
    let from = starts
        .len()
        .checked_sub(TURNS)
        .and_then(|n| starts.get(n))
        .copied()
        .unwrap_or(0);
    items.get(from..).unwrap_or_default()
}

/// The calls that wrote or edited a file and did not fail, with the file each names.
fn changing_calls(items: &[Item]) -> Vec<(&str, &str, String)> {
    let failed: HashSet<&str> = items
        .iter()
        .filter_map(|i| match i {
            Item::ToolResult {
                call_id,
                is_error: true,
                ..
            } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    items
        .iter()
        .filter_map(|i| match i {
            Item::ToolCall {
                call_id,
                name,
                arguments,
            } if (name == "write" || name == "edit") && !failed.contains(call_id.as_str()) => {
                let path = serde_json::from_str::<Value>(arguments)
                    .ok()?
                    .get("path")?
                    .as_str()?
                    .to_string();
                Some((name.as_str(), arguments.as_str(), path))
            }
            _ => None,
        })
        .collect()
}

fn shown(path: &str, cwd: &Path) -> String {
    Path::new(path)
        .strip_prefix(cwd)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string())
}

/// The files the items changed, the latest changed last, at most [`MAX_FILES`].
fn changed(items: &[Item], cwd: &Path) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for (_, _, path) in changing_calls(items) {
        let path = shown(&path, cwd);
        files.retain(|f| f != &path);
        files.push(path);
    }
    let extra = files.len().saturating_sub(MAX_FILES);
    files.split_off(extra)
}

fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

fn prompt(items: &[Item], files: &[String], cwd: &Path) -> String {
    let request = items
        .iter()
        .rev()
        .filter_map(user_text)
        .find(|t| !crate::session::wake::is_news(t))
        .unwrap_or_default();
    let mut calls: Vec<String> = Vec::new();
    let mut size = 0;
    for (name, arguments, path) in changing_calls(items).into_iter().rev() {
        if !files.contains(&shown(&path, cwd)) {
            continue;
        }
        let call = format!("{name} {}", cut(arguments, MAX_CALL_BYTES));
        size += call.len();
        if size > MAX_CALLS_BYTES {
            break;
        }
        calls.push(call);
    }
    calls.reverse();
    let list: Vec<String> = files.iter().map(|f| format!("- {f}")).collect();
    format!(
        "Another agent has just changed files in this project. Review its changes to catch problems before the \
         person relies on them. You can read and search files but not change them.\n\n\
         The person's latest request was:\n{}\n\n\
         The files changed in the last turns:\n{}\n\n\
         The calls that changed them, cut short:\n{}\n\n\
         Read each changed file and the code it touches. Report only problems you can point to in the code: a \
         bug (it does the wrong thing), a risk (it breaks in some case, or is unsafe), or a nit (minor, but worth \
         fixing). Leave out style preferences and anything you are not sure of.\n\n\
         Reply with only a JSON array and no other text. Each finding is {{\"class\": \"bug\" | \"risk\" | \
         \"nit\", \"title\": \"…\", \"description\": \"…\", \"file\": \"path\", \"line\": 12, \"evidence\": \
         \"the code or the reasoning that shows it\"}}. Reply [] when you find nothing.",
        cut(&request, 2_000),
        list.join("\n"),
        calls.join("\n\n"),
    )
}

/// The findings in the reviewer's answer: the JSON array in it, each a finding with a title, at most
/// [`MAX_FINDINGS`]; `None` when the answer holds no array.
fn findings(answer: &str) -> Option<Vec<Finding>> {
    let (from, to) = (answer.find('[')?, answer.rfind(']')?);
    let all = serde_json::from_str::<Vec<Value>>(answer.get(from..=to)?).ok()?;
    let found = all
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Finding>(v).ok())
        .filter(|f| !f.title.trim().is_empty())
        .take(MAX_FINDINGS)
        .map(|mut f| {
            if !CLASSES.contains(&f.class.as_str()) {
                f.class = "risk".into();
            }
            f.id = uuid::Uuid::new_v4().to_string();
            f.verdict = None;
            f
        })
        .collect();
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str, path: &str) -> Item {
        Item::ToolCall {
            call_id: id.into(),
            name: name.into(),
            arguments: json!({ "path": path, "content": "x" }).to_string(),
        }
    }

    fn result(id: &str, is_error: bool) -> Item {
        Item::ToolResult {
            call_id: id.into(),
            output: String::new(),
            is_error,
            images: vec![],
        }
    }

    #[test]
    fn the_files_of_the_last_five_turns_are_reviewed_and_failed_calls_are_not() {
        let mut items = vec![
            Item::user_text("one"),
            call("0", "write", "/p/old.rs"),
            result("0", false),
        ];
        for n in 1..=5 {
            items.push(Item::user_text(format!("turn {n}")));
        }
        items.extend([
            call("1", "edit", "/p/src/a.rs"),
            result("1", false),
            call("2", "write", "/p/b.rs"),
            result("2", true),
            call("3", "read", "/p/c.rs"),
            result("3", false),
            Item::user_text("[Background commands ended: x]"),
            call("4", "write", "/elsewhere/d.rs"),
            result("4", false),
        ]);
        let recent = recent(&items);
        assert_eq!(
            changed(recent, Path::new("/p")),
            ["src/a.rs", "/elsewhere/d.rs"]
        );
        let p = prompt(recent, &changed(recent, Path::new("/p")), Path::new("/p"));
        assert!(p.contains("turn 5") && p.contains("- src/a.rs") && !p.contains("b.rs"));
    }

    #[test]
    fn findings_are_read_from_the_answer_and_verdicts_join_them() {
        let answer = "Here:\n```json\n[{\"class\":\"bug\",\"title\":\"Off by one\",\"file\":\"a.rs\",\"line\":3},\
                      {\"class\":\"odd\",\"title\":\"Leak\"},{\"class\":\"nit\",\"title\":\" \"},{\"title\":\"no class\"}]\n```";
        let f = findings(answer).unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!((f[0].class.as_str(), f[0].line), ("bug", Some(3)));
        assert_eq!(f[1].class, "risk");
        assert_eq!(findings("Nothing found.\n[]"), Some(vec![]));
        assert_eq!(findings("nothing to report"), None);
        assert_eq!(findings(""), None);
        assert_eq!(findings("[cut off"), None);

        let review = Review {
            id: "r".into(),
            at: 1,
            files: vec!["a.rs".into()],
            findings: f.clone(),
        };
        let lines = [
            Line::Review {
                session: "s".into(),
                review: review.clone(),
            },
            Line::Verdict {
                session: "s".into(),
                finding: f[1].id.clone(),
                verdict: "falsePositive".into(),
            },
            Line::Review {
                session: "other".into(),
                review: Review {
                    id: "o".into(),
                    ..review
                },
            },
        ];
        let text: String = lines
            .iter()
            .map(|l| serde_json::to_string(l).unwrap() + "\n")
            .collect::<String>()
            + "not json\n";
        let last = last_of(&text, "s").unwrap();
        assert_eq!(last.id, "r");
        assert_eq!(last.findings[1].verdict.as_deref(), Some("falsePositive"));
        assert_eq!(last.findings[0].verdict, None);
        assert!(last_of(&text, "none").is_none());
    }
}
