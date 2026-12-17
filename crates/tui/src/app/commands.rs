//! Slash commands and the `/help` text.

use super::*;
use crate::keys::Keymap;
use codezal_client::Peer;

/// The line under the word on a new screen: enough to send a first message, and where the rest is. One short line
/// fits a narrow pane whole; the full list would be cut off at its end, where the commands are. The keys are the
/// ones bound to sending, a new line and stopping.
pub fn start_line(keys: &Keymap) -> String {
    let mut parts: Vec<String> = [
        (Action::Send, "send"),
        (Action::Newline, "new line"),
        (Action::Stop, "stop"),
    ]
    .iter()
    .filter_map(|(a, what)| keys.label(*a).map(|k| format!("{k} {what}")))
    .collect();
    parts.push("/help keys and commands".into());
    parts.join(" · ")
}

/// A row of the keys `/help` lists: an action with the keys it is bound to, the same with other words, an action
/// pressed twice, or keys that are no action.
enum KeyRow {
    Action(Action),
    Says(Action, &'static str),
    Twice(Action, &'static str),
    Fixed(&'static str, &'static str),
}

/// When `/help` lists a key row: another agent has neither Codezal's modes nor its rewinding, subagents or
/// background commands, and adds a message sent during a turn only when it takes steering.
#[derive(Clone, Copy)]
enum When {
    Always,
    Codezal,
    Foreign,
    Steering,
    NoSteering,
    /// While the command of that name (without its `/`) is offered.
    Offers(&'static str),
}

impl When {
    fn holds(self, peer: &Peer, hidden: &[&str]) -> bool {
        match self {
            When::Always => true,
            When::Codezal => peer.codezal,
            When::Foreign => !peer.codezal,
            When::Steering => peer.steering,
            When::NoSteering => !peer.steering,
            When::Offers(cmd) => !hidden.contains(&cmd),
        }
    }
}

const KEY_ROWS: &[(KeyRow, When)] = &[
    (KeyRow::Action(Action::Send), When::Steering),
    (
        KeyRow::Says(Action::Send, "send; during a turn, after it"),
        When::NoSteering,
    ),
    (KeyRow::Action(Action::Queue), When::Always),
    (
        KeyRow::Fixed("↑↓", "messages typed before, in an empty input"),
        When::Always,
    ),
    (
        KeyRow::Fixed("↓", "past the last of them, the subagents of the session"),
        When::Offers("agents"),
    ),
    (KeyRow::Action(Action::Newline), When::Always),
    (KeyRow::Fixed("@", "name a file or folder"), When::Always),
    (
        KeyRow::Fixed(
            "!command",
            "run it here; its output goes with your next message (!! sends a message starting with !)",
        ),
        When::Always,
    ),
    (KeyRow::Action(Action::HistorySearch), When::Always),
    (KeyRow::Action(Action::OpenEditor), When::Always),
    (
        KeyRow::Fixed(
            "Ctrl+W, Ctrl+U, Ctrl+K",
            "delete a word, to the line's start, to its end",
        ),
        When::Always,
    ),
    (
        KeyRow::Fixed(
            "Ctrl+A, Ctrl+E, Alt+←→",
            "line start, line end, a word back or on",
        ),
        When::Always,
    ),
    (KeyRow::Action(Action::PastePicture), When::Always),
    (KeyRow::Action(Action::CycleMode), When::Codezal),
    (
        KeyRow::Says(Action::CycleMode, "next of the agent's modes"),
        When::Foreign,
    ),
    (KeyRow::Action(Action::Stop), When::Codezal),
    (
        KeyRow::Says(Action::Stop, "stop the turn, or clear the input"),
        When::Foreign,
    ),
    (
        KeyRow::Twice(Action::Stop, "go back to an earlier message"),
        When::Offers("rewind"),
    ),
    (KeyRow::Action(Action::Interrupt), When::Always),
    (KeyRow::Action(Action::Quit), When::Always),
    (KeyRow::Fixed("wheel", "scroll"), When::Always),
    (KeyRow::Action(Action::PageUp), When::Always),
    (KeyRow::Action(Action::PageDown), When::Always),
    (KeyRow::Action(Action::ScrollTop), When::Always),
    (KeyRow::Action(Action::ScrollBottom), When::Always),
    (KeyRow::Action(Action::ToggleDetails), When::Always),
    (KeyRow::Action(Action::ToggleThoughts), When::Always),
    (KeyRow::Action(Action::Sessions), When::Offers("sessions")),
    (KeyRow::Action(Action::Models), When::Always),
    (KeyRow::Action(Action::Rewind), When::Offers("rewind")),
    (KeyRow::Fixed("drag", "copy text"), When::Always),
    (
        KeyRow::Fixed("click a group or a thought", "open or close it"),
        When::Always,
    ),
    (
        KeyRow::Fixed("click a subagent", "see its work; or /agents"),
        When::Offers("agents"),
    ),
    (
        KeyRow::Fixed(
            "in its work",
            "←→ the others, ↑ back, ↓ the list, Esc Esc stop it",
        ),
        When::Offers("agents"),
    ),
    (
        KeyRow::Fixed(
            "/jobs",
            "commands running in the background: see one's output, Ctrl+D stop one",
        ),
        When::Offers("jobs"),
    ),
];

/// The keys `/help` lists, with what each does, as `keys` binds them, for what `peer` can do; `hidden` are the
/// commands it cannot carry out. An action without a key is left out.
pub(super) fn key_rows(keys: &Keymap, peer: &Peer, hidden: &[&str]) -> Vec<(String, &'static str)> {
    KEY_ROWS
        .iter()
        .filter(|(_, when)| when.holds(peer, hidden))
        .filter_map(|(row, _)| match row {
            KeyRow::Action(a) => {
                let bound = keys.labels(*a);
                (!bound.is_empty()).then(|| (bound, crate::keys::info(*a).help))
            }
            KeyRow::Says(a, what) => {
                let bound = keys.labels(*a);
                (!bound.is_empty()).then_some((bound, *what))
            }
            KeyRow::Twice(a, what) => keys.label(*a).map(|k| (format!("{k} {k}"), *what)),
            KeyRow::Fixed(k, what) => Some((k.to_string(), *what)),
        })
        .collect()
}

/// What `/help` shows: the keys, then the TUI's commands and the agent's, each section in two aligned columns so
/// a name and its description are not read as one run of words. Only what `peer` can do is listed.
pub fn help_text(agent: &[crate::slash::AgentCommand], peer: &Peer, keys: &Keymap) -> String {
    let hidden = foreign::hidden(peer);
    let commands: Vec<(String, &str)> = crate::slash::BUILT_IN
        .iter()
        .filter(|(name, _, _)| !hidden.contains(name))
        .map(|(name, args, description)| {
            let name = match args {
                Some(args) => format!("/{name} {args}"),
                None => format!("/{name}"),
            };
            (name, *description)
        })
        .chain(agent.iter().map(|c| {
            let name = match &c.args {
                Some(args) => format!("/{} {args}", c.name),
                None => format!("/{}", c.name),
            };
            (name, c.description.as_str())
        }))
        .collect();
    let keys = key_rows(keys, peer, &hidden);
    let mut text = String::new();
    for (title, rows) in [("keys", keys), ("commands", commands)] {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(title);
        let width = rows
            .iter()
            .map(|(n, _)| n.chars().count())
            .max()
            .unwrap_or(0);
        for (name, description) in rows {
            let pad = width - name.chars().count();
            // A skill's description can run to a paragraph; its first line is enough to tell what it is for.
            let description = description.lines().next().unwrap_or("");
            text.push_str(&format!("\n  {name}{}  {description}", " ".repeat(pad)));
        }
    }
    text
}

impl App {
    pub(super) async fn command(&mut self, line: &str) {
        let mut parts = line.splitn(2, ' ');
        let cmd = parts.next().unwrap_or_default();
        let arg = parts.next().unwrap_or_default().trim().to_string();
        if self
            .commands
            .iter()
            .any(|c| cmd.strip_prefix('/') == Some(c.name.as_str()))
        {
            // The agent's own command: it goes to the agent as the message.
            if self.busy() {
                self.error("a turn is running; stop it with Esc first");
            } else {
                self.prompt_first(line.to_string()).await;
            }
            return;
        }
        if let Some(why) = self.not_offered(cmd) {
            self.info(why);
            return;
        }
        if self.busy()
            && !matches!(
                cmd,
                "/help"
                    | "/agents"
                    | "/jobs"
                    | "/copy"
                    | "/export"
                    | "/update"
                    | "/status"
                    | "/context-limit"
                    | "/diff"
                    | "/quit"
                    | "/exit"
            )
        {
            self.error("a turn is running; stop it with Esc first");
            return;
        }
        match cmd {
            "/help" => self.entries.push(Entry::Help(help_text(
                &self.commands,
                &self.peer,
                crate::keys::current(),
            ))),
            "/quit" | "/exit" => self.quit = true,
            "/status" => self.show_status(),
            "/diff" => self.show_diff(arg),
            "/worktree" => self.worktree_command(&arg).await,
            // Both start a session with the same model and mode. /new leaves the one before open; /clear closes
            // it, which stops its MCP servers, once the new one has started.
            "/new" | "/clear" => {
                let leaving = self.session.clone();
                self.leave_worktree();
                self.entries = vec![self.banner()];
                self.forget_turns();
                self.forget_shell();
                self.pending = None;
                if !self.new_session().await {
                    return;
                }
                if cmd == "/clear" {
                    if let Some(old) = session_left(leaving, self.session.as_deref()) {
                        self.close_session(old);
                    }
                    self.info("new session; the last one is closed, and /sessions opens it again");
                } else {
                    self.info("new session");
                }
            }
            "/sessions" | "/resume" if arg.is_empty() => {
                self.open_sessions(crate::picker::Listing::Folder)
            }
            "/rewind" => self.open_rewind(),
            "/redo" => self.redo(),
            "/branch" => self.open_branch(),
            "/branches" => self.open_branches(),
            // `/load <id>` is the older name, still taken but no longer listed.
            "/load" | "/resume" => {
                if arg.is_empty() {
                    self.error("usage: /resume <session id>; /sessions lists them");
                    return;
                }
                self.load(arg);
            }
            "/rename" => self.rename(arg).await,
            "/context-limit" => self.context_limit(arg).await,
            "/copy" => {
                let last = self.entries.iter().rev().find_map(|e| match e {
                    Entry::Agent(t) if !t.trim().is_empty() => Some(t.trim().to_string()),
                    _ => None,
                });
                match last {
                    Some(text) => self.copy(&text),
                    None => self.error("no answer to copy yet"),
                }
            }
            "/export" => self.export(&arg),
            "/update" => self.update(),
            "/mode" if arg.is_empty() => self.open_modes(),
            "/thinking" if arg.is_empty() => self.open_thinking(),
            "/thinking" => self.set_thinking(arg.to_lowercase()).await,
            "/agents" => self.open_agents(),
            "/jobs" => self.open_jobs(),
            "/mode" => self.set_mode(arg).await,
            "/providers" | "/login" => self.open_providers(),
            "/model" => {
                if arg.is_empty() {
                    self.open_models(None);
                } else {
                    self.set_model(arg).await;
                }
            }
            _ => self.error(format!("unknown command {cmd}; /help lists them")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Codezal's own agent, as it answers `initialize`.
    fn codezal() -> Peer {
        Peer::from_initialize(&json!({
            "agentCapabilities": {
                "loadSession": true,
                "sessionCapabilities": {"list": {}},
                "_meta": {"steering": {"supported": true}, "codezal": {}}
            }
        }))
    }

    #[test]
    fn help_lists_keys_then_commands_in_aligned_columns() {
        // A description of several lines keeps only its first.
        let agent = vec![crate::slash::AgentCommand::new(
            "skill:deploy",
            "ship it\nUse this skill whenever a release is due.",
        )];
        let keys = Keymap::default();
        let rows = key_rows(&keys, &codezal(), &[]);
        let text = help_text(&agent, &codezal(), &keys);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "keys");
        let commands = lines.iter().position(|l| *l == "commands").unwrap();
        assert_eq!(commands, rows.len() + 1);
        assert!(text.contains("/mode "));
        assert!(lines.last().unwrap().starts_with("  /skill:deploy"));
        assert!(lines.last().unwrap().ends_with("  ship it"));
        // Within a section every description starts in the same column, counted in characters.
        let column = |line: &str, description: &str| {
            line[..line.rfind(description).unwrap()].chars().count()
        };
        let keys: Vec<usize> = lines[1..commands]
            .iter()
            .zip(&rows)
            .map(|(l, (_, d))| column(l, d))
            .collect();
        assert!(keys.iter().all(|c| *c == keys[0]), "{keys:?}");
        let descriptions = crate::slash::BUILT_IN
            .iter()
            .map(|(_, _, d)| *d)
            .chain(["ship it"]);
        let cmds: Vec<usize> = lines[commands + 1..]
            .iter()
            .zip(descriptions)
            .map(|(l, d)| column(l, d))
            .collect();
        assert!(cmds.iter().all(|c| *c == cmds[0]), "{cmds:?}");
    }

    #[test]
    fn help_and_the_start_line_show_the_keys_as_bound() {
        let mut problems = Vec::new();
        let keys = Keymap::read(
            Some(
                &serde_json::json!({"historySearch": "ctrl+f", "stop": "ctrl+x", "sessions": "f2"}),
            ),
            &mut problems,
        );
        assert!(problems.is_empty(), "{problems:?}");
        let text = help_text(&[], &codezal(), &keys);
        assert!(text.contains("  Ctrl+F "), "{text}");
        assert!(!text.contains("Ctrl+R"), "{text}");
        assert!(text.contains("  Ctrl+X Ctrl+X "), "{text}");
        assert!(text.contains("  F2 "), "{text}");
        // An action without a key is not listed.
        assert!(!help_text(&[], &codezal(), &Keymap::default()).contains("as /sessions"));
        assert_eq!(
            start_line(&Keymap::default()),
            "Enter send · Ctrl+J new line · Esc stop · /help keys and commands"
        );
        assert_eq!(
            start_line(&keys),
            "Enter send · Ctrl+J new line · Ctrl+X stop · /help keys and commands"
        );
    }

    #[test]
    fn help_lists_only_what_another_agent_can_do() {
        let other = Peer::from_initialize(&json!({"agentCapabilities": {"loadSession": true}}));
        let split = |peer: &Peer| {
            let text = help_text(&[], peer, &Keymap::default());
            let at = text.find("\ncommands\n").unwrap();
            (text[..at].to_string(), text[at..].to_string())
        };
        let (keys, commands) = split(&codezal());
        assert!(commands.contains("\n  /rewind ") && commands.contains("\n  /sessions "));
        for row in [
            "full access, auto, ask, plan",
            "  Esc Esc ",
            "/jobs",
            "click a subagent",
            "during a turn, add to it",
        ] {
            assert!(keys.contains(row), "{row}: {keys}");
        }
        let (keys, commands) = split(&other);
        assert!(!commands.contains("\n  /rewind ") && !commands.contains("\n  /sessions "));
        assert!(commands.contains("\n  /resume "));
        // Its modes, stopping and messages during a turn are its own; Codezal's rewinding, subagents and background
        // commands are not there.
        for row in [
            "full access",
            "Esc Esc",
            "/jobs",
            "subagent",
            "go back to an earlier message",
            "add to it",
            "as /sessions",
        ] {
            assert!(!keys.contains(row), "{row}: {keys}");
        }
        for row in [
            "next of the agent's modes",
            "stop the turn, or clear the input",
            "during a turn, after it",
        ] {
            assert!(keys.contains(row), "{row}: {keys}");
        }
    }
}
