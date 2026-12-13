//! Commands the user has run at fixed points of a turn: before a prompt goes to the model, before and after a tool
//! call, and when the model ends its turn. A hook can check, format or log what happens, and can refuse a call or
//! send the model back to work by exiting with status 2.
//!
//! Hooks run programs, so they come only from the user's own settings: the config file's `hooks` and its
//! `projects` entries. A repository's `.codezal/config.json` cannot set them; opening a repository is not
//! trusting it.

use std::path::Path;
use std::time::Duration;

use codezal_exec::{CommandSpec, Outcome, Reaper};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

/// How long a hook may run when it does not say.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// What a hook may write before only its end is kept.
const MAX_OUTPUT: usize = 16 * 1024;
/// The exit status with which a hook refuses, or asks for more.
pub const BLOCK: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A prompt from the person, before the model sees it. Exit 2 refuses it; what an exit 0 writes is added to it.
    BeforePrompt,
    /// A tool call the model made, before it is asked about or runs. Exit 2 refuses it, with the output as the
    /// reason the model gets.
    BeforeTool,
    /// A tool call that ran. Exit 2 adds the output to the call's result, for the model to act on.
    AfterTool,
    /// The model ended its turn. Exit 2 gives it the output as a new message, and it goes on.
    AfterTurn,
}

impl Event {
    pub fn name(self) -> &'static str {
        match self {
            Event::BeforePrompt => "beforePrompt",
            Event::BeforeTool => "beforeTool",
            Event::AfterTool => "afterTool",
            Event::AfterTurn => "afterTurn",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hook {
    /// Tool names it runs for, `|` between them and `*` for any text; `None` for all. Only tool events look at it.
    pub matcher: Option<String>,
    pub command: String,
    pub timeout: Duration,
}

impl Hook {
    fn matches(&self, tool: Option<&str>) -> bool {
        match (&self.matcher, tool) {
            (None, _) | (_, None) => true,
            (Some(m), Some(tool)) => m.split('|').any(|p| glob(p.trim(), tool)),
        }
    }
}

/// Whether `name` is `pattern`, where `*` stands for any text.
pub(crate) fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    let (Some(&first), Some(&last)) = (parts.first(), parts.last()) else {
        return false;
    };
    if !name.starts_with(first) || !name.ends_with(last) || name.len() < first.len() + last.len() {
        return false;
    }
    let Some(mut rest) = name.get(first.len()..name.len() - last.len()) else {
        return false;
    };
    for middle in parts.iter().skip(1).take(parts.len() - 2) {
        match rest.find(middle).and_then(|i| rest.get(i + middle.len()..)) {
            Some(after) => rest = after,
            None => return false,
        }
    }
    true
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hooks {
    pub before_prompt: Vec<Hook>,
    pub before_tool: Vec<Hook>,
    pub after_tool: Vec<Hook>,
    pub after_turn: Vec<Hook>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileHooks {
    #[serde(default)]
    before_prompt: Vec<FileHook>,
    #[serde(default)]
    before_tool: Vec<FileHook>,
    #[serde(default)]
    after_tool: Vec<FileHook>,
    #[serde(default)]
    after_turn: Vec<FileHook>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileHook {
    #[serde(rename = "match")]
    matcher: Option<String>,
    command: String,
    /// Seconds.
    timeout: Option<u64>,
}

impl Hooks {
    /// The hooks `v` sets; when it is malformed none of them are used, and why is said in `problems`.
    pub fn read(v: Value, from: &str, problems: &mut Vec<String>) -> Hooks {
        let file: FileHooks = match serde_json::from_value(v) {
            Ok(f) => f,
            Err(e) => {
                problems.push(format!("{from} was left out ({e})"));
                return Hooks::default();
            }
        };
        let list = |hooks: Vec<FileHook>, problems: &mut Vec<String>| {
            hooks
                .into_iter()
                .filter_map(|h| {
                    if h.command.trim().is_empty() {
                        problems.push(format!("{from}: a hook with no `command` was left out"));
                        return None;
                    }
                    Some(Hook {
                        matcher: h
                            .matcher
                            .filter(|m| !m.trim().is_empty() && m.trim() != "*"),
                        command: h.command,
                        timeout: h
                            .timeout
                            .filter(|s| *s > 0)
                            .map(Duration::from_secs)
                            .unwrap_or(DEFAULT_TIMEOUT),
                    })
                })
                .collect::<Vec<_>>()
        };
        Hooks {
            before_prompt: list(file.before_prompt, problems),
            before_tool: list(file.before_tool, problems),
            after_tool: list(file.after_tool, problems),
            after_turn: list(file.after_turn, problems),
        }
    }

    /// These hooks, then `more`'s.
    pub fn extend(&mut self, more: Hooks) {
        self.before_prompt.extend(more.before_prompt);
        self.before_tool.extend(more.before_tool);
        self.after_tool.extend(more.after_tool);
        self.after_turn.extend(more.after_turn);
    }

    pub fn of(&self, event: Event) -> &[Hook] {
        match event {
            Event::BeforePrompt => &self.before_prompt,
            Event::BeforeTool => &self.before_tool,
            Event::AfterTool => &self.after_tool,
            Event::AfterTurn => &self.after_turn,
        }
    }
}

/// The hooks for sessions in `cwd`: the config file's, then those of its `projects` entry for the folder.
pub fn for_folder(config: &crate::config::Config, cwd: &Path) -> Hooks {
    let mut hooks = config.hooks.clone();
    let (project, _) = crate::config::project_settings(config, cwd);
    hooks.extend(project.hooks);
    hooks
}

/// What the hooks for one event said.
#[derive(Debug, Default, PartialEq)]
pub struct Said {
    /// What the first hook that exited with [`BLOCK`] wrote; the hooks after it did not run.
    pub blocked: Option<String>,
    /// What the hooks that exited with 0 wrote, those that wrote anything.
    pub output: Vec<String>,
}

/// Where hooks run.
pub struct Place<'a> {
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
    pub reaper: Option<&'a Reaper>,
    pub session_id: &'a str,
}

/// Runs the hooks of `event` that match `tool`, one after another, each with `data` as its input. A hook that
/// fails in another way, or does not finish in time, is logged and passed over: a broken hook does not stop work.
pub async fn run(
    hooks: &[Hook],
    event: Event,
    tool: Option<&str>,
    data: Value,
    at: &Place<'_>,
    cancel: &CancellationToken,
) -> Said {
    let mut said = Said::default();
    let hooks: Vec<&Hook> = hooks.iter().filter(|h| h.matches(tool)).collect();
    if hooks.is_empty() {
        return said;
    }
    let mut input = json!({
        "event": event.name(),
        "sessionId": at.session_id,
        "cwd": at.cwd,
    });
    if let (Value::Object(all), Value::Object(more)) = (&mut input, data) {
        all.extend(more);
    }
    // The input goes in a file rather than the environment, which a large edit would overflow.
    let file = match write_input(&input) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!("the {} hooks did not run: {e}", event.name());
            return said;
        }
    };
    let mut env = at.env.to_vec();
    env.push(("CODEZAL_HOOK_EVENT".into(), event.name().into()));
    env.push((
        "CODEZAL_HOOK_INPUT".into(),
        file.path().display().to_string(),
    ));
    env.push(("CODEZAL_SESSION_ID".into(), at.session_id.into()));
    if let Some(tool) = tool {
        env.push(("CODEZAL_TOOL_NAME".into(), tool.into()));
    }
    for hook in hooks {
        if cancel.is_cancelled() {
            break;
        }
        let spec = CommandSpec {
            command: &hook.command,
            cwd: at.cwd,
            env: env.clone(),
            timeout: hook.timeout,
            max_output: MAX_OUTPUT,
            sandbox: None,
        };
        let out = match codezal_exec::run(spec, cancel.child_token(), at.reaper).await {
            Ok(out) => out,
            Err(e) => {
                tracing::warn!(
                    "{} hook `{}` did not start: {e:#}",
                    event.name(),
                    hook.command
                );
                continue;
            }
        };
        let text = out.output.trim().to_string();
        match out.outcome {
            Outcome::Exited(0) => {
                if !text.is_empty() {
                    said.output.push(text);
                }
            }
            Outcome::Exited(BLOCK) => {
                said.blocked = Some(if text.is_empty() {
                    format!("`{}` gave no reason", hook.command)
                } else {
                    text
                });
                break;
            }
            Outcome::Cancelled => break,
            other => tracing::warn!(
                "{} hook `{}` ended with {other:?}: {}",
                event.name(),
                hook.command,
                text.chars().take(500).collect::<String>()
            ),
        }
    }
    said
}

fn write_input(input: &Value) -> std::io::Result<tempfile::NamedTempFile> {
    use std::io::Write;
    let mut file = tempfile::Builder::new()
        .prefix("codezal-hook-")
        .suffix(".json")
        .tempfile()?;
    file.write_all(input.to_string().as_bytes())?;
    file.flush()?;
    Ok(file)
}

/// At most this much of a tool's result goes to its hooks.
pub const RESULT_CHARS: usize = 20_000;

/// The first `max` characters of `text`.
pub fn clipped(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_matches_the_tools_it_names() {
        let hook = |m: &str| Hook {
            matcher: Some(m.into()),
            command: "true".into(),
            timeout: DEFAULT_TIMEOUT,
        };
        assert!(hook("edit|write").matches(Some("write")));
        assert!(!hook("edit|write").matches(Some("bash")));
        assert!(hook("mcp__*").matches(Some("mcp__github__list")));
        assert!(hook("*_fetch").matches(Some("web_fetch")));
        assert!(hook("a*c*e").matches(Some("abcde")));
        assert!(!hook("a*c*e").matches(Some("abde")));
        assert!(!hook("ab*ba").matches(Some("aba")));
        assert!(hook("edit").matches(None));
    }

    #[test]
    fn hooks_are_read_with_their_problems() {
        let mut problems = Vec::new();
        let hooks = Hooks::read(
            json!({
                "beforeTool": [{"match": "bash", "command": "check", "timeout": 5}],
                "afterTurn": [{"command": " "}, {"match": "*", "command": "test"}]
            }),
            "`hooks`",
            &mut problems,
        );
        assert_eq!(hooks.before_tool[0].matcher.as_deref(), Some("bash"));
        assert_eq!(hooks.before_tool[0].timeout, Duration::from_secs(5));
        assert_eq!(hooks.after_turn.len(), 1);
        assert_eq!(hooks.after_turn[0].matcher, None);
        assert_eq!(problems.len(), 1);

        let mut problems = Vec::new();
        let none = Hooks::read(json!({"beforeEdit": []}), "`hooks`", &mut problems);
        assert_eq!(none, Hooks::default());
        assert!(problems[0].contains("beforeEdit"), "{problems:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_refuses_with_status_2_and_the_rest_do_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let hook = |command: &str| Hook {
            matcher: None,
            command: command.into(),
            timeout: DEFAULT_TIMEOUT,
        };
        let hooks = [
            hook("echo fine"),
            hook("exit 1"),
            hook("cat \"$CODEZAL_HOOK_INPUT\"; echo; echo \"$CODEZAL_TOOL_NAME\" >&2; exit 2"),
            hook("touch ran"),
        ];
        let at = Place {
            cwd: dir.path(),
            env: &[("PATH".into(), std::env::var("PATH").unwrap())],
            reaper: None,
            session_id: "s1",
        };
        let said = run(
            &hooks,
            Event::BeforeTool,
            Some("bash"),
            json!({"tool": "bash"}),
            &at,
            &CancellationToken::new(),
        )
        .await;
        assert_eq!(said.output, ["fine"]);
        let blocked = said.blocked.unwrap();
        assert!(blocked.contains(r#""event":"beforeTool""#), "{blocked}");
        assert!(blocked.contains(r#""tool":"bash""#), "{blocked}");
        assert!(blocked.ends_with("bash"), "{blocked}");
        assert!(!dir.path().join("ran").exists());
    }
}
