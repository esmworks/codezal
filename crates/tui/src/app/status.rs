//! `/status`: what the session runs with, in one block, and `/diff`'s glue to the transcript.

use super::*;

/// One of the session's MCP servers as the agent reported it.
#[derive(Debug, Clone, PartialEq)]
pub struct McpServer {
    pub name: String,
    pub connected: bool,
    pub tools: u64,
    pub error: Option<String>,
}

impl McpServer {
    pub(super) fn from_value(v: &Value) -> Option<McpServer> {
        Some(McpServer {
            name: v.get("name")?.as_str()?.to_string(),
            connected: v.get("state").and_then(Value::as_str) == Some("connected"),
            tools: v.get("tools").and_then(Value::as_u64).unwrap_or(0),
            error: v
                .get("error")
                .and_then(Value::as_str)
                .map(|e| e.lines().next().unwrap_or("").to_string()),
        })
    }

    fn label(&self) -> String {
        let tools = match self.tools {
            1 => "1 tool".to_string(),
            n => format!("{n} tools"),
        };
        match (self.connected, &self.error) {
            (true, None) => format!("{}: connected, {tools}", self.name),
            (true, Some(e)) => format!("{}: connected, {tools}; {e}", self.name),
            (false, e) => format!(
                "{}: failed: {}",
                self.name,
                e.as_deref().unwrap_or("did not connect")
            ),
        }
    }
}

/// What `/status` shows, read from the app.
pub(super) struct Status<'a> {
    pub version: &'a str,
    pub session: Option<&'a str>,
    pub title: Option<&'a str>,
    pub folder: String,
    pub branch: Option<&'a str>,
    /// The model and the provider it is from.
    pub model: String,
    pub mode: &'a str,
    pub thinking: &'a str,
    pub context: Option<(u64, u64)>,
    pub tokens: (u64, u64),
    pub cache_read: Option<u64>,
    pub cost: Option<&'a codezal_protocol::Cost>,
    pub jobs: Option<String>,
    pub instruction_files: Vec<String>,
    pub mcp_servers: &'a [McpServer],
}

/// The block: a heading, then a name and its value(s) per row, the values in one column. A row with several
/// values puts each on a line of its own, under the first.
pub(super) fn status_text(s: &Status) -> String {
    let one = |v: String| vec![v];
    let mut rows: Vec<(&str, Vec<String>)> = vec![("codezal", one(s.version.to_string()))];
    rows.push((
        "session",
        one(match (s.session, s.title) {
            (Some(id), Some(t)) => format!("{id} · {t}"),
            (Some(id), None) => id.to_string(),
            (None, _) => "none yet".into(),
        }),
    ));
    rows.push(("folder", one(s.folder.clone())));
    if let Some(b) = s.branch {
        rows.push(("branch", one(b.to_string())));
    }
    rows.push(("model", one(s.model.clone())));
    rows.push(("mode", one(s.mode.to_string())));
    rows.push((
        "thinking",
        one(match s.thinking {
            "" => "default".to_string(),
            t => t.to_string(),
        }),
    ));
    rows.push((
        "context",
        one(match s.context {
            Some((used, size)) => {
                let label = crate::view::context_label(used, size);
                label.strip_prefix("context ").unwrap_or(&label).to_string()
            }
            None => "not measured yet".into(),
        }),
    ));
    let mut tokens = format!(
        "↑{} ↓{}",
        crate::view::tokens(s.tokens.0),
        crate::view::tokens(s.tokens.1)
    );
    if let Some(read) = s.cache_read {
        tokens.push_str(&format!(
            " · {}",
            crate::view::cache_label(read, s.tokens.0)
        ));
    }
    rows.push(("tokens", one(tokens)));
    if let Some(c) = s.cost {
        rows.push(("cost", one(crate::view::cost_label(c))));
    }
    rows.push((
        "jobs",
        one(s.jobs.clone().unwrap_or_else(|| "none running".into())),
    ));
    let or_none = |list: Vec<String>| {
        if list.is_empty() {
            vec!["none".to_string()]
        } else {
            list
        }
    };
    rows.push(("instructions", or_none(s.instruction_files.clone())));
    rows.push((
        "mcp",
        or_none(s.mcp_servers.iter().map(McpServer::label).collect()),
    ));
    let width = rows
        .iter()
        .map(|(n, _)| n.chars().count())
        .max()
        .unwrap_or(0);
    let mut text = String::from("status");
    for (name, values) in rows {
        for (i, value) in values.iter().enumerate() {
            let name = if i == 0 { name } else { "" };
            let pad = width - name.chars().count();
            text.push_str(&format!("\n  {name}{}  {value}", " ".repeat(pad)));
        }
    }
    text
}

/// How long `/status` waits for the agent before it shows what the session's opening said.
const STATUS_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The agent's answer to `/status` when it is for `open`, the session open now, and it answered; an answer for a
/// session left meanwhile would put that session's lists on this one.
fn status_answer(open: Option<&str>, asked: &str, r: Result<Value, RpcError>) -> Option<Value> {
    (open == Some(asked)).then_some(r.ok()).flatten()
}

/// The instruction files and MCP servers in `v`, the agent's `{instructionFiles, mcpServers}`; `None` for a list
/// it does not give.
fn status_lists(v: &Value) -> (Option<Vec<String>>, Option<Vec<McpServer>>) {
    let files = v
        .get("instructionFiles")
        .and_then(Value::as_array)
        .map(|f| {
            f.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        });
    let servers = v
        .get("mcpServers")
        .and_then(Value::as_array)
        .map(|s| s.iter().filter_map(McpServer::from_value).collect());
    (files, servers)
}

impl App {
    /// `/status`: asks the agent for the session's instruction files and MCP servers as they are now, so an
    /// `AGENTS.md` written since the session opened is listed, then shows the block. An agent without the request,
    /// one that fails it or one that does not answer within [`STATUS_WAIT`] leaves them as the session's opening
    /// said, so `/status` always shows.
    pub(super) fn show_status(&mut self) {
        let Some(session) = self.session.clone().filter(|_| self.peer.codezal) else {
            self.show_status_now();
            return;
        };
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let asked = client.request(method::SESSION_STATUS, json!({"sessionId": session}));
            let r = tokio::time::timeout(STATUS_WAIT, asked)
                .await
                .unwrap_or_else(|_| Err(RpcError::internal("the agent did not answer")));
            let _ = tx.send(Done::Status(session, r));
        });
    }

    pub(super) fn status_answered(&mut self, session: String, r: Result<Value, RpcError>) {
        if let Some(v) = status_answer(self.session.as_deref(), &session, r) {
            self.take_status(&v);
        }
        self.show_status_now();
    }

    /// What `/status` shows of the session from `v`; a list the agent does not give is left as it was.
    pub(super) fn take_status(&mut self, v: &Value) {
        let (files, servers) = status_lists(v);
        if let Some(files) = files {
            self.instruction_files = files;
        }
        if let Some(servers) = servers {
            self.mcp_servers = servers;
        }
    }

    fn show_status_now(&mut self) {
        let model = if self.model.is_empty() {
            "the agent's default".to_string()
        } else {
            let name = model_label(&self.model);
            match pickers::model_provider(&self.model) {
                Some(p) => format!("{name} · {}", self.provider_name(p)),
                None => name.to_string(),
            }
        };
        let text = status_text(&Status {
            version: env!("CARGO_PKG_VERSION"),
            session: self.session.as_deref(),
            title: self.title.as_deref(),
            folder: crate::view::home_relative(&self.cwd),
            branch: self.branch.as_deref(),
            model,
            mode: &self.mode,
            thinking: &self.thinking,
            context: self.context,
            tokens: self.tokens,
            cache_read: self.cache_read,
            cost: self.cost.as_ref(),
            jobs: crate::jobs::status_label(&self.jobs),
            instruction_files: self
                .instruction_files
                .iter()
                .map(|f| crate::view::home_relative(f))
                .collect(),
            mcp_servers: &self.mcp_servers,
        });
        self.entries.push(Entry::Help(text));
        self.scroll_up.set(0);
    }

    /// `/diff [path]`: git runs in the background, so a slow repository does not hold up the screen.
    pub(super) fn show_diff(&mut self, path: String) {
        let (tx, cwd) = (self.done_tx.clone(), self.cwd.clone());
        tokio::spawn(async move {
            let path = (!path.is_empty()).then_some(path);
            let found = crate::gitdiff::find(std::path::Path::new(&cwd), path.as_deref()).await;
            let _ = tx.send(Done::Diff(found));
        });
    }

    pub(super) fn diff_found(&mut self, found: crate::gitdiff::Found) {
        match found {
            crate::gitdiff::Found::Changes(shown) => self.entries.push(Entry::Diff(shown)),
            crate::gitdiff::Found::Nothing(why) => self.info(why),
            crate::gitdiff::Found::Failed(why) => self.error(why),
        }
        self.scroll_up.set(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_answer_counts_only_for_the_session_it_was_asked_for() {
        let v = json!({"instructionFiles": ["/p/AGENTS.md"]});
        assert_eq!(
            status_answer(Some("a"), "a", Ok(v.clone())),
            Some(v.clone())
        );
        // The session was left, or closed, while the agent answered.
        assert_eq!(status_answer(Some("b"), "a", Ok(v.clone())), None);
        assert_eq!(status_answer(None, "a", Ok(v)), None);
        // An agent without the request, or one that did not answer in time.
        let failed = Err(RpcError::internal("the agent did not answer"));
        assert_eq!(status_answer(Some("a"), "a", failed), None);
    }

    #[test]
    fn a_status_answer_replaces_only_the_lists_it_gives() {
        let (files, servers) = status_lists(&json!({
            "instructionFiles": ["/p/AGENTS.md", 3],
            "mcpServers": [{"name": "docs", "state": "connected", "tools": 2}, {"state": "failed"}],
        }));
        assert_eq!(files, Some(vec!["/p/AGENTS.md".to_string()]));
        let servers = servers.unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(
            (
                servers[0].name.as_str(),
                servers[0].connected,
                servers[0].tools
            ),
            ("docs", true, 2)
        );
        assert_eq!(status_lists(&json!({})), (None, None));
        assert_eq!(
            status_lists(&json!({"instructionFiles": []})).0,
            Some(vec![])
        );
    }

    #[test]
    fn status_lists_each_value_in_one_column() {
        let servers = vec![
            McpServer::from_value(&json!({"name": "docs", "state": "connected", "tools": 3})).unwrap(),
            McpServer::from_value(
                &json!({"name": "db", "state": "failed", "tools": 0, "error": "connection refused\nat line 2"}),
            )
            .unwrap(),
        ];
        let cost = codezal_protocol::Cost {
            amount: 0.0042,
            currency: "USD".into(),
        };
        let text = status_text(&Status {
            version: "1.2.3",
            session: Some("abc"),
            title: Some("Fix the parser"),
            folder: "~/code/x".into(),
            branch: Some("main"),
            model: "gpt-5 · OpenAI".into(),
            mode: "ask",
            thinking: "",
            context: Some((1_600, 200_000)),
            tokens: (81_000, 1_200),
            cache_read: Some(64_000),
            cost: Some(&cost),
            jobs: None,
            instruction_files: vec!["~/.codezal/AGENTS.md".into(), "~/code/x/AGENTS.md".into()],
            mcp_servers: &servers,
        });
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "status");
        for want in [
            "  codezal       1.2.3",
            "  session       abc · Fix the parser",
            "  folder        ~/code/x",
            "  branch        main",
            "  model         gpt-5 · OpenAI",
            "  mode          ask",
            "  thinking      default",
            "  context       1.6k/200k <1%",
            "  tokens        ↑81k ↓1.2k · cache 64k 79%",
            "  cost          $0.004",
            "  jobs          none running",
            "  instructions  ~/.codezal/AGENTS.md",
            "                ~/code/x/AGENTS.md",
            "  mcp           docs: connected, 3 tools",
            "                db: failed: connection refused",
        ] {
            assert!(lines.contains(&want), "{want:?} not in\n{text}");
        }
        // Nothing known yet reads as such, not as an empty row.
        let bare = status_text(&Status {
            version: "1",
            session: None,
            title: None,
            folder: "/w".into(),
            branch: None,
            model: "m".into(),
            mode: "ask",
            thinking: "high",
            context: None,
            tokens: (0, 0),
            cache_read: None,
            cost: None,
            jobs: Some("1 background command".into()),
            instruction_files: vec![],
            mcp_servers: &[],
        });
        assert!(bare.contains("  session       none yet"));
        assert!(!bare.contains("branch"));
        assert!(!bare.contains("cost"));
        assert!(bare.contains("  context       not measured yet"));
        assert!(bare.contains("  jobs          1 background command"));
        assert!(bare.contains("  instructions  none"));
        assert!(bare.contains("  mcp           none"));
    }
}
