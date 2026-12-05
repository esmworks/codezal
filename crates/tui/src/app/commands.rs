//! Slash commands and the `/help` text.

use super::*;

/// The line under the word on a new screen: enough to send a first message, and where the rest is. One short line
/// fits a narrow pane whole; the full list would be cut off at its end, where the commands are.
pub const START: &str = "Enter send · Ctrl+J new line · Esc stop · /help keys and commands";

/// The keys `/help` lists, with what each does.
pub(super) const KEYS: &[(&str, &str)] = &[
    ("Enter", "send; during a turn, add to it"),
    ("Tab", "during a turn, send after it"),
    ("↑↓", "messages typed before, in an empty input"),
    ("↓", "past the last of them, the subagents of the session"),
    (
        "Ctrl+J",
        "new line; Alt+Enter too, and Shift+Enter where the terminal tells it from Enter",
    ),
    ("@", "name a file or folder"),
    (
        "!command",
        "run it here; its output goes with your next message (!! sends a message starting with !)",
    ),
    ("Ctrl+R", "find an earlier message by its words"),
    ("Ctrl+G", "write the message in $VISUAL or $EDITOR"),
    (
        "Ctrl+W, Ctrl+U, Ctrl+K",
        "delete a word, to the line's start, to its end",
    ),
    (
        "Ctrl+A, Ctrl+E, Alt+←→",
        "line start, line end, a word back or on",
    ),
    ("Ctrl+V", "paste a picture from the clipboard"),
    ("Shift+Tab", "next mode: full access, ask, plan"),
    ("Esc", "stop the turn, or clear the input"),
    ("Esc Esc", "go back to an earlier message"),
    ("Ctrl+C", "stop the turn, clear the input, or quit"),
    ("Ctrl+D", "quit when the input is empty"),
    ("wheel, PgUp/PgDn", "scroll"),
    ("Ctrl+Home, Ctrl+End", "oldest, latest"),
    (
        "Ctrl+O",
        "show every call and its whole output, and thoughts whole",
    ),
    ("Ctrl+T", "show thoughts whole, or on one line each"),
    ("drag", "copy text"),
    ("click a group or a thought", "open or close it"),
    ("click a subagent", "see its work; or /agents"),
    (
        "in its work",
        "←→ the others, ↑ back, ↓ the list, Esc Esc stop it",
    ),
    (
        "/jobs",
        "commands running in the background: see one's output, Ctrl+D stop one",
    ),
];

/// What `/help` shows: the keys, then the TUI's commands and the agent's, each section in two aligned columns so
/// a name and its description are not read as one run of words.
pub fn help_text(agent: &[(String, String)]) -> String {
    let commands: Vec<(String, &str)> = crate::slash::BUILT_IN
        .iter()
        .map(|(name, args, description)| {
            let name = match args {
                Some(args) => format!("/{name} {args}"),
                None => format!("/{name}"),
            };
            (name, *description)
        })
        .chain(agent.iter().map(|(n, d)| (format!("/{n}"), d.as_str())))
        .collect();
    let keys: Vec<(String, &str)> = KEYS.iter().map(|(k, d)| (k.to_string(), *d)).collect();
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
            .any(|(n, _)| cmd.strip_prefix('/') == Some(n.as_str()))
        {
            // The agent's own command: it goes to the agent as the message.
            if self.busy() {
                self.error("a turn is running; stop it with Esc first");
            } else {
                self.send_prompt(line.to_string());
            }
            return;
        }
        if self.busy()
            && !matches!(
                cmd,
                "/help" | "/agents" | "/jobs" | "/copy" | "/export" | "/update" | "/quit" | "/exit"
            )
        {
            self.error("a turn is running; stop it with Esc first");
            return;
        }
        match cmd {
            "/help" => self.entries.push(Entry::Help(help_text(&self.commands))),
            "/quit" | "/exit" => self.quit = true,
            // Both start a session with the same model and mode. /new leaves the one before open; /clear closes
            // it, which stops its MCP servers, once the new one has started.
            "/new" | "/clear" => {
                let leaving = self.session.clone();
                self.entries = vec![self.banner()];
                self.forget_turns();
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
            "/sessions" | "/resume" if arg.is_empty() => self.open_sessions(false),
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
            // A running codezal does not replace itself: on Windows its program cannot be written over while it
            // runs, and a session should not change under the person using it.
            "/update" => match &self.newer {
                Some(v) => self.info(format!(
                    "codezal {v} is out (this is {}): quit and run `codezal update`, which installs it the way \
                     codezal was installed",
                    env!("CARGO_PKG_VERSION")
                )),
                None => self.info(format!(
                    "this is codezal {}; quit and run `codezal update` to look for a newer one and install it",
                    env!("CARGO_PKG_VERSION")
                )),
            },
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
        let agent = vec![(
            "skill:deploy".to_string(),
            "ship it\nUse this skill whenever a release is due.".to_string(),
        )];
        let text = help_text(&agent);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "keys");
        let commands = lines.iter().position(|l| *l == "commands").unwrap();
        assert_eq!(commands, KEYS.len() + 1);
        assert!(text.contains("/mode "));
        assert!(lines.last().unwrap().starts_with("  /skill:deploy"));
        assert!(lines.last().unwrap().ends_with("  ship it"));
        // Within a section every description starts in the same column, counted in characters.
        let column = |line: &str, description: &str| {
            line[..line.rfind(description).unwrap()].chars().count()
        };
        let keys: Vec<usize> = lines[1..commands]
            .iter()
            .zip(KEYS)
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
}
