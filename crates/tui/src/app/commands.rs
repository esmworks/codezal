//! Slash commands and the `/help` text.

use super::*;
use crate::keys::Keymap;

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

/// A row of the keys `/help` lists: an action with the keys it is bound to, an action pressed twice, or keys that
/// are no action.
enum KeyRow {
    Action(Action),
    Twice(Action, &'static str),
    Fixed(&'static str, &'static str),
}

const KEY_ROWS: &[KeyRow] = &[
    KeyRow::Action(Action::Send),
    KeyRow::Action(Action::Queue),
    KeyRow::Fixed("↑↓", "messages typed before, in an empty input"),
    KeyRow::Fixed("↓", "past the last of them, the subagents of the session"),
    KeyRow::Action(Action::Newline),
    KeyRow::Fixed("@", "name a file or folder"),
    KeyRow::Fixed(
        "!command",
        "run it here; its output goes with your next message (!! sends a message starting with !)",
    ),
    KeyRow::Action(Action::HistorySearch),
    KeyRow::Action(Action::OpenEditor),
    KeyRow::Fixed(
        "Ctrl+W, Ctrl+U, Ctrl+K",
        "delete a word, to the line's start, to its end",
    ),
    KeyRow::Fixed(
        "Ctrl+A, Ctrl+E, Alt+←→",
        "line start, line end, a word back or on",
    ),
    KeyRow::Action(Action::PastePicture),
    KeyRow::Action(Action::CycleMode),
    KeyRow::Action(Action::Stop),
    KeyRow::Twice(Action::Stop, "go back to an earlier message"),
    KeyRow::Action(Action::Interrupt),
    KeyRow::Action(Action::Quit),
    KeyRow::Fixed("wheel", "scroll"),
    KeyRow::Action(Action::PageUp),
    KeyRow::Action(Action::PageDown),
    KeyRow::Action(Action::ScrollTop),
    KeyRow::Action(Action::ScrollBottom),
    KeyRow::Action(Action::ToggleDetails),
    KeyRow::Action(Action::ToggleThoughts),
    KeyRow::Action(Action::Sessions),
    KeyRow::Action(Action::Models),
    KeyRow::Action(Action::Rewind),
    KeyRow::Fixed("drag", "copy text"),
    KeyRow::Fixed("click a group or a thought", "open or close it"),
    KeyRow::Fixed("click a subagent", "see its work; or /agents"),
    KeyRow::Fixed(
        "in its work",
        "←→ the others, ↑ back, ↓ the list, Esc Esc stop it",
    ),
    KeyRow::Fixed(
        "/jobs",
        "commands running in the background: see one's output, Ctrl+D stop one",
    ),
];

/// The keys `/help` lists, with what each does, as `keys` binds them. An action without a key is left out.
pub(super) fn key_rows(keys: &Keymap) -> Vec<(String, &'static str)> {
    KEY_ROWS
        .iter()
        .filter_map(|row| match row {
            KeyRow::Action(a) => {
                let bound = keys.labels(*a);
                (!bound.is_empty()).then(|| (bound, crate::keys::info(*a).help))
            }
            KeyRow::Twice(a, what) => keys.label(*a).map(|k| (format!("{k} {k}"), *what)),
            KeyRow::Fixed(k, what) => Some((k.to_string(), *what)),
        })
        .collect()
}

/// What `/help` shows: the keys, then the TUI's commands and the agent's, each section in two aligned columns so
/// a name and its description are not read as one run of words.
pub fn help_text(agent: &[crate::slash::AgentCommand], hidden: &[&str], keys: &Keymap) -> String {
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
    let keys = key_rows(keys);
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
                self.send_prompt(line.to_string());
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
                &foreign::hidden(&self.peer),
                crate::keys::current(),
            ))),
            "/quit" | "/exit" => self.quit = true,
            "/status" => self.show_status(),
            "/diff" => self.show_diff(arg),
            // Both start a session with the same model and mode. /new leaves the one before open; /clear closes
            // it, which stops its MCP servers, once the new one has started.
            "/new" | "/clear" => {
                let leaving = self.session.clone();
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

    #[test]
    fn help_lists_keys_then_commands_in_aligned_columns() {
        // A description of several lines keeps only its first.
        let agent = vec![crate::slash::AgentCommand::new(
            "skill:deploy",
            "ship it\nUse this skill whenever a release is due.",
        )];
        let keys = Keymap::default();
        let rows = key_rows(&keys);
        let text = help_text(&agent, &[], &keys);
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
        let text = help_text(&[], &[], &keys);
        assert!(text.contains("  Ctrl+F "), "{text}");
        assert!(!text.contains("Ctrl+R"), "{text}");
        assert!(text.contains("  Ctrl+X Ctrl+X "), "{text}");
        assert!(text.contains("  F2 "), "{text}");
        // An action without a key is not listed.
        assert!(!help_text(&[], &[], &Keymap::default()).contains("as /sessions"));
        // A command the agent cannot carry out is not listed among the commands.
        let commands = |hidden: &[&str]| {
            let text = help_text(&[], hidden, &Keymap::default());
            let at = text.find("\ncommands\n").unwrap();
            text[at..].to_string()
        };
        assert!(commands(&[]).contains("\n  /rewind "));
        assert!(!commands(&["rewind"]).contains("\n  /rewind "));
        assert_eq!(
            start_line(&Keymap::default()),
            "Enter send · Ctrl+J new line · Esc stop · /help keys and commands"
        );
        assert_eq!(
            start_line(&keys),
            "Enter send · Ctrl+J new line · Ctrl+X stop · /help keys and commands"
        );
    }
}
