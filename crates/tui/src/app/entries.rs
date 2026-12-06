//! The transcript's entries, and how a session's updates are read into them.

use super::*;

// Most entries are tool calls: boxing the call would cost each of them an allocation to save a few hundred bytes on
// the few messages.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    User(String),
    /// News the agent put in for the model, which starts a turn as a message does: a background command ended,
    /// or the alarm the model set went off. The person did not write it.
    News(String),
    Agent(String),
    Thought(String),
    Tool {
        id: String,
        title: String,
        kind: Option<ToolKind>,
        /// Shown after the title in a dimmer colour: a command's timeout, the lines a read asked for.
        detail: String,
        status: ToolCallStatus,
        output: String,
        /// How long the call ran, when it ran in this TUI (not for a replayed session).
        took: Option<Duration>,
        /// A subagent's own tool calls, counted on its row rather than shown as calls of their own.
        children: Vec<SubCall>,
        /// A call of the `subagent` tool, drawn as a row of its own rather than as a tool's output.
        subagent: bool,
        /// The subagent's session, where its work can be read, once the agent names it.
        sub_session: Option<String>,
        /// When the subagent started working: subagents called together wait for a free place, and the time
        /// shown is its own.
        started: Option<Instant>,
        /// The change it makes to a file, or would make while it waits to be allowed.
        diff: Option<crate::diff::Change>,
        /// A shell command the agent marks as only looking around (`sed -n`, `grep`, `ls`): drawn with the reads.
        looks: bool,
        /// What a shell command does in the model's words, shown in place of the command's title; empty when it
        /// gave none.
        about: String,
    },
    Plan(Vec<PlanEntry>),
    /// The logo, the version and the help at the top of the transcript, and a line on a newer release when one is
    /// out.
    Banner(Option<String>),
    /// The `/help` list: a row per key or command, cut at the screen's edge rather than wrapped, so a long
    /// description cannot push the next name out of its column.
    Help(String),
    /// `/diff`'s changes, for the person only: they are never sent to the model.
    Diff(crate::gitdiff::Shown),
    Info(String),
    Error(String),
}

/// One tool call of a subagent.
#[derive(Debug, Clone, PartialEq)]
pub struct SubCall {
    pub id: String,
    pub title: String,
    pub status: ToolCallStatus,
}

/// The call a subagent's tool call belongs to, which the agent names in `_meta`.
pub(super) fn parent_call(meta: Option<&Value>) -> Option<String> {
    meta?
        .pointer("/codezal/parentToolCallId")?
        .as_str()
        .map(str::to_string)
}

impl Entry {
    pub fn is_subagent(&self) -> bool {
        matches!(self, Entry::Tool { subagent: true, .. })
    }
}

/// Whether the agent marks a shell command as one that only looks around.
pub(super) fn looks_only(meta: Option<&Value>) -> bool {
    meta.and_then(|m| m.pointer("/codezal/looksOnly"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// Whether the agent marks a call as one of the `subagent` tool, and the session it names for it.
pub(super) fn subagent_meta(meta: Option<&Value>) -> (bool, Option<String>) {
    let Some(m) = meta.and_then(|m| m.get("codezal")) else {
        return (false, None);
    };
    let session = m
        .get("subagentSessionId")
        .and_then(Value::as_str)
        .map(str::to_string);
    (
        m.get("subagent").and_then(Value::as_bool) == Some(true),
        session,
    )
}

/// The text a tool call update carries, for the call's output: its text, and the files it changed.
pub(super) fn update_text(u: &codezal_protocol::ToolCallUpdate) -> Option<String> {
    u.content.as_ref().map(|c| {
        c.iter()
            .filter_map(|c| match c {
                ToolCallContent::Content {
                    content: ContentBlock::Text { text },
                } => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// The change to a file a call's update or permission question carries.
pub(super) fn update_diff(u: &codezal_protocol::ToolCallUpdate) -> Option<crate::diff::Change> {
    u.content.as_ref()?.iter().find_map(|c| match c {
        ToolCallContent::Diff {
            old_text, new_text, ..
        } => Some(crate::diff::Change::new(old_text.as_deref(), new_text)),
        _ => None,
    })
}

/// A call's title without a leading `cd` into `cwd`, the folder every command of the session runs in already,
/// which would take half of many a command's line and say nothing. A `cd` anywhere else is kept.
pub(super) fn short_title(title: String, cwd: &str) -> String {
    let cwd = cwd.trim_end_matches('/');
    // The root has nothing to match a folder against: `cd /x` would read as `cd /` and `x`.
    if cwd.is_empty() {
        return title;
    }
    let rest = title
        .strip_prefix("cd ")
        .map(str::trim_start)
        .and_then(|r| {
            ["\"", "'", ""].iter().find_map(|q| {
                let r = r.strip_prefix(q)?.strip_prefix(cwd)?;
                r.strip_prefix('/').unwrap_or(r).strip_prefix(q)
            })
        })
        .map(str::trim_start)
        .and_then(|r| r.strip_prefix("&&").or_else(|| r.strip_prefix(';')))
        .map(str::trim_start)
        .filter(|r| !r.is_empty());
    match rest {
        Some(r) => r.to_string(),
        None => title,
    }
}

/// Whether a user message's `_meta` marks it as news the agent put in, not something the person wrote.
pub(super) fn is_news(meta: Option<&Value>) -> bool {
    meta.and_then(|m| m.pointer("/codezal/news"))
        .and_then(Value::as_bool)
        == Some(true)
}

impl Entry {
    /// Whether the entry starts a turn: a message from the person, or news that woke the agent.
    pub fn starts_turn(&self) -> bool {
        matches!(self, Entry::User(_) | Entry::News(_))
    }
}

/// A subagent's history, from the updates that replay it, as the entries of its own transcript. Commands' titles
/// leave out a `cd` into `cwd`.
pub fn entries_from(updates: Vec<SessionUpdate>, cwd: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for update in updates {
        match update {
            SessionUpdate::UserMessageChunk {
                content: ContentBlock::Text { text },
                meta,
                ..
            } if is_news(meta.as_ref()) => entries.push(Entry::News(text)),
            SessionUpdate::UserMessageChunk {
                content: ContentBlock::Text { text },
                ..
            } => match entries.last_mut() {
                Some(Entry::User(s)) => {
                    s.push('\n');
                    s.push_str(&text);
                }
                _ => entries.push(Entry::User(text)),
            },
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::Text { text },
                ..
            } => match entries.last_mut() {
                Some(Entry::Agent(s)) => s.push_str(&text),
                _ => entries.push(Entry::Agent(text)),
            },
            SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::Text { text },
                ..
            } => match entries.last_mut() {
                Some(Entry::Thought(s)) => s.push_str(&text),
                _ if text.trim().is_empty() => {}
                _ => entries.push(Entry::Thought(text)),
            },
            SessionUpdate::ToolCall(t) => entries.push(Entry::Tool {
                id: t.tool_call_id,
                detail: tool_detail(t.kind, t.raw_input.as_ref()),
                about: tool_about(t.kind, t.raw_input.as_ref()),
                kind: t.kind,
                title: short_title(t.title, cwd),
                status: t.status.unwrap_or(ToolCallStatus::Pending),
                output: String::new(),
                took: None,
                children: Vec::new(),
                subagent: false,
                sub_session: None,
                started: None,
                looks: looks_only(t.meta.as_ref()),
                diff: None,
            }),
            SessionUpdate::ToolCallUpdate(u) => {
                let text = update_text(&u);
                let change = update_diff(&u);
                let found = entries
                    .iter_mut()
                    .rev()
                    .find(|e| matches!(e, Entry::Tool { id, .. } if *id == u.tool_call_id));
                if let Some(Entry::Tool {
                    status,
                    output,
                    diff,
                    ..
                }) = found
                {
                    if let Some(s) = u.status {
                        *status = s;
                    }
                    if let Some(t) = text {
                        *output = t;
                    }
                    if change.is_some() {
                        *diff = change;
                    }
                }
            }
            _ => {}
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_the_agent_put_in_is_not_taken_for_the_persons_message_but_starts_a_turn() {
        let updates: Vec<SessionUpdate> = serde_json::from_value(json!([
            {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "build"}},
            {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "[Background commands ended: bg1]"},
             "_meta": {"codezal": {"news": true}}},
        ]))
        .unwrap();
        let entries = entries_from(updates, "/p");
        assert_eq!(
            entries,
            [
                Entry::User("build".into()),
                Entry::News("[Background commands ended: bg1]".into())
            ]
        );
        assert!(entries.iter().all(Entry::starts_turn));
    }

    #[test]
    fn a_subagents_work_reads_as_a_transcript_of_its_own() {
        let updates: Vec<SessionUpdate> = serde_json::from_value(json!([
            {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "find it"}},
            {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "where"}},
            {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Looking"}},
            {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": " now."}},
            {"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "ls", "kind": "execute",
             "status": "pending", "rawInput": {"command": "ls"}},
            {"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
             "content": [{"type": "content", "content": {"type": "text", "text": "a\nb"}}]},
            {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Found."}}
        ]))
        .unwrap();
        let entries = entries_from(updates, "/w");
        assert_eq!(entries.len(), 5, "{entries:?}");
        assert_eq!(entries[0], Entry::User("find it".into()));
        assert_eq!(entries[1], Entry::Thought("where".into()));
        assert_eq!(entries[2], Entry::Agent("Looking now.".into()));
        assert!(matches!(
            &entries[3],
            Entry::Tool { title, status: ToolCallStatus::Completed, output, subagent: false, .. }
                if title == "ls" && output == "a\nb"
        ));
        assert_eq!(entries[4], Entry::Agent("Found.".into()));
    }

    #[test]
    fn a_cd_into_the_working_folder_is_left_out_of_a_title() {
        let short = |t: &str| short_title(t.into(), "/Users/me/code");
        assert_eq!(
            short("cd /Users/me/code && sed -n 1,9p a.rs"),
            "sed -n 1,9p a.rs"
        );
        assert_eq!(short("cd \"/Users/me/code/\" && ls"), "ls");
        assert_eq!(short("cd '/Users/me/code'; ls"), "ls");
        // Somewhere else, a folder that only starts the same, or nothing after it: kept as it is.
        assert_eq!(
            short("cd /Users/me/code/sub && ls"),
            "cd /Users/me/code/sub && ls"
        );
        assert_eq!(
            short("cd /Users/me/codezal && ls"),
            "cd /Users/me/codezal && ls"
        );
        assert_eq!(short("cd /Users/me/code"), "cd /Users/me/code");
        assert_eq!(short_title("cd / && ls".into(), "/"), "cd / && ls");
    }

    #[test]
    fn thinking_with_no_words_makes_no_thought() {
        let updates: Vec<SessionUpdate> = serde_json::from_value(json!([
            {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "go"}},
            {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "\n "}},
            {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done."}},
            {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": ""}},
            {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Then"}},
            {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "\n"}}
        ]))
        .unwrap();
        assert_eq!(
            entries_from(updates, "/w"),
            [
                Entry::User("go".into()),
                Entry::Agent("Done.".into()),
                Entry::Thought("Then\n".into())
            ]
        );
    }

    #[test]
    fn a_command_keeps_what_the_model_said_it_does() {
        let updates: Vec<SessionUpdate> = serde_json::from_value(json!([
            {"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "git status", "kind": "execute",
             "status": "pending", "rawInput": {"command": "git status", "description": "Showing\n  the status"}},
            {"sessionUpdate": "tool_call", "toolCallId": "c2", "title": "Read a", "kind": "read",
             "status": "pending", "rawInput": {"path": "a", "description": "not a command's"}}
        ]))
        .unwrap();
        let entries = entries_from(updates, "/w");
        let abouts: Vec<&str> = entries
            .iter()
            .filter_map(|e| match e {
                Entry::Tool { about, .. } => Some(about.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(abouts, ["Showing the status", ""]);
    }

    #[test]
    fn the_agent_marks_a_subagents_call_and_names_its_session() {
        assert_eq!(subagent_meta(None), (false, None));
        assert_eq!(
            subagent_meta(Some(&json!({"codezal": {"parentToolCallId": "p"}}))),
            (false, None)
        );
        assert_eq!(
            subagent_meta(Some(&json!({"codezal": {"subagent": true}}))),
            (true, None)
        );
        assert_eq!(
            subagent_meta(Some(
                &json!({"codezal": {"subagent": true, "subagentSessionId": "kid"}})
            )),
            (true, Some("kid".into()))
        );
    }
}
