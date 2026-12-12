//! The commands another agent left running in the background. Codezal's own agent lists its commands when asked;
//! another (Claude Code's) says nothing of them once their call is done. Told that the window reads terminals,
//! though, it keeps the terminal of such a call open until the command ends: a call that is done while its terminal
//! has not exited still runs, and the exit that comes later is its end. They are kept by session, for every chat
//! the window hears, so a chat left while one runs is kept open for it (see [`crate::away`]). For Codezal's own
//! agent the same is known from its answers to the list of commands, with the alarm a model set, which closing the
//! session would also stop.

use std::collections::HashMap;
use std::time::Instant;

use codezal_protocol::{Job, JobsResult, SessionUpdate, ToolCallStatus};
use serde_json::Value;

use crate::words;

/// A command that went on after its call.
#[derive(Clone, Debug)]
struct Command {
    call: String,
    /// The agent's id for it, as its call's output names it, else the call's.
    id: String,
    command: String,
    /// The file its output goes to, as its call's output names it.
    path: Option<String>,
    since: Instant,
    /// When its terminal exited, and its exit code when the agent said it.
    ended: Option<(Instant, Option<i64>)>,
}

/// A call with a terminal whose end is not known yet.
struct Open {
    session: String,
    command: String,
    since: Instant,
    /// What its terminal showed, for the output file it names.
    said: String,
}

#[derive(Default)]
pub struct Detached {
    open: HashMap<String, Open>,
    by_session: HashMap<String, Vec<Command>>,
    /// Whether Codezal's own agent, when it last listed a chat's commands, had one running or an alarm set.
    waits: HashMap<String, bool>,
}

impl Detached {
    /// Takes in one update of chat `session`.
    pub fn note(&mut self, session: &str, update: &SessionUpdate) {
        match update {
            SessionUpdate::ToolCall(c) if c.meta.as_ref().is_some_and(has_terminal) => {
                let command = c
                    .raw_input
                    .as_ref()
                    .and_then(|v| v.get("command"))
                    .and_then(Value::as_str)
                    .and_then(|c| c.lines().find(|l| !l.trim().is_empty()))
                    .map_or_else(|| c.title.clone(), |l| l.trim().to_owned());
                self.open.insert(
                    c.tool_call_id.clone(),
                    Open {
                        session: session.to_owned(),
                        command,
                        since: Instant::now(),
                        said: String::new(),
                    },
                );
            }
            SessionUpdate::ToolCallUpdate(u) => {
                let id = &u.tool_call_id;
                let meta = u.meta.as_ref();
                if let Some(o) = self.open.get_mut(id) {
                    if let Some(all) = meta.and_then(|m| m.pointer("/terminal_output/data")) {
                        o.said = all.as_str().unwrap_or_default().to_owned();
                    } else if let Some(more) =
                        meta.and_then(|m| m.pointer("/terminal_output_delta/data"))
                    {
                        o.said.push_str(more.as_str().unwrap_or_default());
                    }
                }
                if let Some(exit) = meta.and_then(|m| m.get("terminal_exit")) {
                    // A command that ran while its call waited ends with its call; one that went on ends now.
                    if self.open.remove(id).is_none() {
                        let code = exit.get("exit_code").and_then(Value::as_i64);
                        for c in self.by_session.values_mut().flatten() {
                            if &c.call == id && c.ended.is_none() {
                                c.ended = Some((Instant::now(), code));
                            }
                        }
                    }
                    return;
                }
                match u.status {
                    Some(ToolCallStatus::Completed) => {
                        if let Some(o) = self.open.remove(id) {
                            let (task, path) = named(&o.said);
                            self.by_session.entry(o.session).or_default().push(Command {
                                call: id.clone(),
                                id: task.unwrap_or_else(|| id.clone()),
                                command: o.command,
                                path,
                                since: o.since,
                                ended: None,
                            });
                        }
                    }
                    Some(ToolCallStatus::Failed) => {
                        self.open.remove(id);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Codezal's own agent listed chat `session`'s commands.
    pub fn listed(&mut self, session: &str, r: &Result<JobsResult, String>) {
        if let Ok(r) = r {
            let waits = r.alarm.is_some() || r.jobs.iter().any(|j| j.ended.is_none());
            self.waits.insert(session.to_owned(), waits);
        }
    }

    /// Whether a command chat `session` left in the background still runs, or an alarm waits in it.
    pub fn runs(&self, session: &str) -> bool {
        self.waits.get(session) == Some(&true)
            || self
                .by_session
                .get(session)
                .is_some_and(|v| v.iter().any(|c| c.ended.is_none()))
    }

    /// Forgets chat `session`'s commands: its session is closed, and what ran in it with it.
    pub fn forget(&mut self, session: &str) {
        self.by_session.remove(session);
        self.waits.remove(session);
        self.open.retain(|_, o| o.session != session);
    }

    /// Chat `session`'s commands as the Background tab lists commands: how long each has run, or ran, and how much
    /// output its file holds.
    pub fn jobs(&self, session: &str) -> Vec<Job> {
        let Some(list) = self.by_session.get(session) else {
            return Vec::new();
        };
        list.iter()
            .map(|c| {
                let end = c.ended.map_or_else(Instant::now, |e| e.0);
                Job {
                    id: c.id.clone(),
                    command: c.command.clone(),
                    path: c.path.clone().unwrap_or_default(),
                    seconds: end.duration_since(c.since).as_secs_f64(),
                    bytes: c
                        .path
                        .as_ref()
                        .and_then(|p| std::fs::metadata(p).ok())
                        .map_or(0, |m| m.len()),
                    ended: c.ended.map(|(_, code)| match code {
                        Some(n) => format!("exited with code {n}"),
                        None => words::done().to_owned(),
                    }),
                }
            })
            .collect()
    }
}

/// Whether a call's `_meta` gives it a terminal.
fn has_terminal(meta: &Value) -> bool {
    meta.get("terminal_info").is_some()
}

/// The id and the output file a background command's call names in its output, as Claude Code words it:
/// "Command running in background with ID: b1ec32zyh. Output is being written to: /tmp/…/b1ec32zyh.output."
fn named(said: &str) -> (Option<String>, Option<String>) {
    let after = |key: &str| {
        let rest = &said[said.find(key)? + key.len()..];
        let word = rest.split_whitespace().next()?;
        let word = word.strip_suffix('.').unwrap_or(word);
        (!word.is_empty()).then(|| word.to_owned())
    };
    (after("with ID:"), after("written to:"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn update(v: Value) -> SessionUpdate {
        serde_json::from_value(v).expect("an update")
    }

    fn call(d: &mut Detached, id: &str) {
        d.note(
            "s",
            &update(json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "Watch the build",
                "kind": "execute", "status": "pending", "rawInput": {"command": "while true; do sleep 60; done"},
                "_meta": {"terminal_info": {"terminal_id": id}}})),
        );
    }

    #[test]
    fn a_call_done_while_its_terminal_runs_goes_on_until_the_terminal_exits() {
        let mut d = Detached::default();
        call(&mut d, "t1");
        let said = "Command running in background with ID: b1ec32zyh. Output is being written to: \
                    /tmp/x/tasks/b1ec32zyh.output. You will be notified when it completes.";
        d.note(
            "s",
            &update(
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                "_meta": {"terminal_output": {"terminal_id": "t1", "data": said}}}),
            ),
        );
        d.note(
            "s",
            &update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed",
                "_meta": {"claudeCode": {"toolName": "Bash"}}})),
        );
        assert!(d.runs("s"));
        let jobs = d.jobs("s");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, "b1ec32zyh");
        assert_eq!(jobs[0].command, "while true; do sleep 60; done");
        assert_eq!(jobs[0].path, "/tmp/x/tasks/b1ec32zyh.output");
        assert_eq!(jobs[0].ended, None);
        d.note(
            "s",
            &update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                "_meta": {"terminal_exit": {"terminal_id": "t1", "exit_code": null, "signal": null}}})),
        );
        assert!(!d.runs("s"));
        assert!(d.jobs("s")[0].ended.is_some());
    }

    #[test]
    fn a_command_whose_terminal_exits_with_its_call_never_went_on() {
        let mut d = Detached::default();
        call(&mut d, "t1");
        d.note(
            "s",
            &update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed",
                "_meta": {"terminal_exit": {"terminal_id": "t1", "exit_code": 0, "signal": null}}})),
        );
        assert!(!d.runs("s"));
        assert!(d.jobs("s").is_empty());
    }

    #[test]
    fn codezal_s_own_commands_and_alarm_are_known_from_its_list() {
        let mut d = Detached::default();
        let list = |v: Value| Ok(serde_json::from_value::<JobsResult>(v).unwrap());
        d.listed("s", &list(json!({"jobs": [{"id": "bg1", "command": "make", "path": "/tmp/o", "seconds": 1.0, "bytes": 0}]})));
        assert!(d.runs("s"));
        d.listed(
            "s",
            &list(json!({"jobs": [], "alarm": {"seconds": 60.0, "note": "check"}})),
        );
        assert!(d.runs("s"));
        d.listed("s", &list(json!({"jobs": []})));
        assert!(!d.runs("s"));
    }

    #[test]
    fn a_closed_session_takes_its_commands_with_it() {
        let mut d = Detached::default();
        call(&mut d, "t1");
        d.note(
            "s",
            &update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"})),
        );
        assert!(d.runs("s"));
        d.forget("s");
        assert!(!d.runs("s"));
    }
}
