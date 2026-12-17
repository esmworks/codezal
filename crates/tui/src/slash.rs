//! The list of commands shown above the input while you type a `/` word.

/// A command the list can offer.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// What the name is shown after: `/` for a command, `@` for a file.
    pub sigil: char,
    /// Without the leading `/` or `@`.
    pub name: String,
    /// What follows the name, shown after it: `<title>` for what the command needs, `[target]` for what it
    /// takes if given.
    pub args: Option<String>,
    /// Whether the command needs `args` before it can run, so choosing it waits for them instead of running it.
    pub needs_args: bool,
    pub description: String,
}

/// A command the agent announced (`available_commands_update`).
#[derive(Clone, Debug, PartialEq)]
pub struct AgentCommand {
    pub name: String,
    pub description: String,
    /// What follows the name, from the command's input hint; see [`AgentCommand::from_announced`].
    pub args: Option<String>,
}

impl AgentCommand {
    #[cfg(test)]
    pub fn new(name: &str, description: &str) -> Self {
        AgentCommand {
            name: name.to_string(),
            description: description.to_string(),
            args: None,
        }
    }

    /// The command from one entry of `available_commands`; `None` without a name. The input hint becomes what
    /// the list shows after the name: one already written as `<required> [optional]` is kept and "no arguments" is
    /// dropped. Any other is free text, which ACP does not mark as needed or not, so it goes in square brackets,
    /// "(optional)" taken off: a command the agent runs without it is not held back for words it does not need.
    /// An agent's own `help` is left out: the TUI's `/help` lists the agent's commands too, along with the keys,
    /// which the agent's would leave out of reach.
    pub fn from_announced(c: &serde_json::Value) -> Option<Self> {
        let name = c.get("name")?.as_str()?.to_string();
        if name == "help" {
            return None;
        }
        let description = c
            .get("description")
            .and_then(|d| d.as_str())
            .unwrap_or_default()
            .to_string();
        let hint = c
            .pointer("/input/hint")
            .and_then(|h| h.as_str())
            .map(str::trim)
            .filter(|h| !h.is_empty() && *h != "no arguments");
        let args = hint.map(|h| {
            if h.starts_with('<') || h.starts_with('[') {
                h.to_string()
            } else {
                format!("[{}]", h.strip_suffix("(optional)").unwrap_or(h).trim_end())
            }
        });
        Some(AgentCommand {
            name,
            description,
            args,
        })
    }

    /// Whether the command needs its arguments before it can run: the hint was written out with a required `<one>`
    /// first, as an MCP prompt's is.
    pub fn needs_args(&self) -> bool {
        self.args.as_deref().is_some_and(|a| a.starts_with('<'))
    }
}

/// The TUI's own commands, in the order the list shows them before you type a letter.
pub const BUILT_IN: &[(&str, Option<&str>, &str)] = &[
    ("new", None, "start a new session"),
    ("clear", None, "start a new session and close this one"),
    ("sessions", None, "find, open or delete a session"),
    ("resume", None, "open a session; or /resume <id>"),
    ("model", None, "choose the model; or /model <name>"),
    (
        "providers",
        None,
        "connect a provider, or work on a subscription",
    ),
    ("mode", None, "ask before tools run, or not; or /mode <id>"),
    (
        "thinking",
        None,
        "how hard the model thinks; or /thinking <level>",
    ),
    ("agents", None, "see the work of a subagent of this session"),
    (
        "jobs",
        None,
        "see or stop the commands running in the background",
    ),
    ("rewind", None, "go back to an earlier message, files too"),
    ("redo", None, "undo the last /rewind"),
    (
        "branch",
        None,
        "branch the conversation at an earlier message",
    ),
    (
        "branches",
        None,
        "switch to another branch of this conversation",
    ),
    ("rename", Some("<title>"), "give this session a title"),
    (
        "status",
        None,
        "the session's model, mode, context, instructions and MCP servers",
    ),
    (
        "diff",
        None,
        "the working tree's changes against HEAD; or /diff <path>",
    ),
    (
        "worktree",
        Some("[merge|keep|discard|commit|on|off|always|ask|never]"),
        "where this chat works; bring its worktree's work back, keep or drop it",
    ),
    (
        "context-limit",
        None,
        "the most context before it is summarised; or /context-limit <200k|off>",
    ),
    ("copy", None, "copy the last answer"),
    (
        "export",
        None,
        "save the conversation as Markdown; or /export <file>",
    ),
    ("update", None, "look for a newer codezal and install it"),
    ("help", None, "keys and commands"),
    ("quit", None, "leave codezal"),
];

/// Rows of the list at most; more scroll.
pub const VISIBLE: usize = 8;

/// The commands that match `input`, best first, or none when the list should be closed: the input is not a
/// single `/` word, so a command and its argument, a path and a message all leave it closed.
pub fn matches(input: &str, agent: &[AgentCommand]) -> Vec<Item> {
    let Some(query) = input.strip_prefix('/') else {
        return Vec::new();
    };
    if query.contains(char::is_whitespace) || query.contains('/') {
        return Vec::new();
    }
    let all = BUILT_IN
        .iter()
        .map(|(name, args, description)| Item {
            sigil: '/',
            name: name.to_string(),
            args: args.map(str::to_string),
            needs_args: args.is_some(),
            description: description.to_string(),
        })
        .chain(agent.iter().map(|c| Item {
            sigil: '/',
            name: c.name.clone(),
            args: c.args.clone(),
            needs_args: c.needs_args(),
            description: c.description.clone(),
        }));
    let query = query.to_lowercase();
    let mut scored: Vec<(u32, Item)> = all
        .filter_map(|item| {
            // A skill matches by its own name too, so "/dep" finds "/skill:deploy".
            let bare = item.name.strip_prefix("skill:");
            let score = [Some(item.name.as_str()), bare]
                .into_iter()
                .flatten()
                .filter_map(|n| score(&query, &n.to_lowercase()))
                .min()?;
            Some((score, item))
        })
        .collect();
    // A stable sort keeps the list's own order among equal scores.
    scored.sort_by_key(|(s, _)| *s);
    scored.into_iter().map(|(_, item)| item).collect()
}

/// How well `query` matches `name`, lower is better: a prefix beats a run of letters further in, which beats
/// letters scattered in order. None when the letters do not all appear in order.
pub fn score(query: &str, name: &str) -> Option<u32> {
    // A whole name typed out is the one meant, before the longer names it begins ("/mode" before "/model").
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if let Some(at) = name.find(query) {
        return Some(100 + at as u32);
    }
    let mut gaps = 0;
    let mut rest = name.chars();
    for q in query.chars() {
        let mut skipped = 0;
        loop {
            let c = rest.next()?;
            if c == q {
                break;
            }
            skipped += 1;
        }
        gaps += skipped;
    }
    Some(1000 + gaps)
}

/// The first row shown so that `selected` is on screen, given the first row shown before.
pub fn window(first: usize, selected: usize, len: usize) -> usize {
    let rows = VISIBLE.min(len);
    let first = first.min(len.saturating_sub(rows));
    if selected < first {
        selected
    } else if selected >= first + rows {
        selected + 1 - rows
    } else {
        first
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(input: &str, agent: &[AgentCommand]) -> Vec<String> {
        matches(input, agent).into_iter().map(|i| i.name).collect()
    }

    #[test]
    fn a_slash_alone_lists_every_command_in_order() {
        let agent = vec![AgentCommand::new("skill:deploy", "ship it")];
        let all = names("/", &agent);
        assert_eq!(all.first().map(String::as_str), Some("new"));
        assert_eq!(all.last().map(String::as_str), Some("skill:deploy"));
        assert_eq!(all.len(), BUILT_IN.len() + 1);
        // A whole name typed out comes before the longer ones it begins.
        assert_eq!(names("/mode", &[])[0], "mode");
        assert_eq!(names("/mod", &[])[0], "model");
    }

    #[test]
    fn letters_narrow_the_list_and_a_prefix_comes_first() {
        let agent = vec![AgentCommand::new("skill:model-check", "")];
        assert_eq!(names("/mo", &agent), ["model", "mode", "skill:model-check"]);
        assert_eq!(names("/cl", &agent), ["clear", "context-limit"]);
        assert_eq!(names("/ne", &agent)[0], "new");
        // Letters in order, not side by side.
        assert_eq!(names("/sss", &[]), ["sessions"]);
        assert!(names("/zzz", &[]).is_empty());
    }

    #[test]
    fn a_skill_matches_by_its_own_name() {
        let agent = vec![AgentCommand::new("skill:deploy", "")];
        assert_eq!(names("/dep", &agent), ["skill:deploy"]);
        assert_eq!(names("/skill:d", &agent), ["skill:deploy"]);
    }

    #[test]
    fn an_agent_command_shows_what_it_takes_and_waits_only_for_what_it_needs() {
        let read = |hint: serde_json::Value| {
            AgentCommand::from_announced(&serde_json::json!({
                "name": "review", "description": "look", "input": hint,
            }))
            .unwrap()
        };
        let review = read(serde_json::json!({"hint": "target (optional)"}));
        assert_eq!(review.args.as_deref(), Some("[target]"));
        assert!(!review.needs_args());
        let item = &matches("/rev", &[review])[0];
        assert_eq!(
            (item.args.as_deref(), item.needs_args),
            (Some("[target]"), false)
        );
        // An MCP prompt's usage is already written out; "no arguments" shows nothing.
        let prompt = read(serde_json::json!({"hint": "<city> [unit]"}));
        assert_eq!(prompt.args.as_deref(), Some("<city> [unit]"));
        assert!(prompt.needs_args());
        assert_eq!(read(serde_json::json!({"hint": "no arguments"})).args, None);
        // Free text says nothing of whether it is needed: shown, but Enter still runs the command.
        let free = read(serde_json::json!({"hint": "additional instructions"}));
        assert_eq!(free.args.as_deref(), Some("[additional instructions]"));
        assert!(!free.needs_args());
        assert_eq!(read(serde_json::Value::Null).args, None);
        // The TUI's own /help, which lists the agent's commands, is kept.
        assert!(AgentCommand::from_announced(
            &serde_json::json!({"name": "help", "description": "x"})
        )
        .is_none());
    }

    #[test]
    fn the_list_closes_once_the_word_ends() {
        assert!(names("/resume 2", &[]).is_empty());
        assert!(names("/usr/bin", &[]).is_empty());
        assert!(names("hello", &[]).is_empty());
    }

    #[test]
    fn the_window_follows_the_selection() {
        assert_eq!(window(0, 3, 20), 0);
        assert_eq!(window(0, VISIBLE, 20), 1);
        assert_eq!(window(5, 2, 20), 2);
        // Fewer rows than before: the window does not run past the end.
        assert_eq!(window(10, 3, 4), 0);
    }
}
