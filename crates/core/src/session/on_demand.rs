//! MCP tools given to the model when it needs them. Every tool's definition goes with every request, and MCP servers
//! can bring hundreds of tools with long schemas: a handful of servers filled more than half of a 200k window before
//! the conversation began. Compaction could not help, as it shortens the history and not the tool list, so every
//! call summarised again and freed almost nothing.
//!
//! So once the MCP tools would take more than [`SHARE_PERCENT`] of the window, they are held back. The model gets
//! [`NAME`] instead, whose description names every held tool. A search loads the tools it finds, which are declared
//! from the next model call on, and the model calls them by their own names, through the same permission checks as
//! any tool. A tool stays loaded for the rest of the session, after compaction too. A tool called in the history is
//! loaded as well, so a session opened again declares the tools its history calls. The loaded tools come after the
//! others in the order they were loaded, so the tool list only grows at its end.
//!
//! A client names the tools that are always given (`_meta.codezal.directTools`, patterns like `enabledTools`): the
//! few a session uses all the time are cheaper declared than searched for each time.

use std::collections::{HashMap, HashSet};

use codezal_providers::{Item, ToolSpec};
use codezal_tools::{Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};

use super::Session;

/// The name of the search the model loads held tools with.
pub const NAME: &str = "tool_search";

/// The share of the context window, in percent, that the MCP tools may take before they are held back.
pub const SHARE_PERCENT: u64 = 10;

/// How many tools a search loads unless it asks for another number, and the most it may ask for.
const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 10;

/// A query term in a tool's own name weighs this many times one in its description: the name says what the tool
/// does, a description also mentions what it does not.
const NAME_WEIGHT: f64 = 3.0;

/// Whether a tool can be held back: one of an MCP server's that the client does not want always given.
fn holdable(name: &str, direct: &[String]) -> bool {
    name.starts_with("mcp__") && !direct.iter().any(|p| crate::hooks::glob(p, name))
}

/// The tools a request declares, from `all` (the session's, in their order), which holds the search where the
/// session has it. `setting` is the config's
/// `toolSearch`: unset, the MCP tools are held back once they would take more than [`SHARE_PERCENT`] of `window`.
pub(crate) fn declared(
    all: Vec<ToolSpec>,
    direct: &[String],
    loaded: &[String],
    window: u64,
    setting: Option<bool>,
) -> Vec<ToolSpec> {
    // A session without the search (a subagent whose agent names its tools) gets every tool it has.
    if !all.iter().any(|t| t.name == NAME) {
        return all;
    }
    let (held, mut given): (Vec<ToolSpec>, Vec<ToolSpec>) = all
        .into_iter()
        .filter(|t| t.name != NAME)
        .partition(|t| holdable(&t.name, direct));
    let hold = match setting {
        Some(on) => on,
        None => {
            let size = serde_json::to_string(&held).map_or(0, |t| crate::compact::text_tokens(&t));
            (size as u64) * 100 > window * SHARE_PERCENT
        }
    };
    if held.is_empty() || !hold {
        given.extend(held);
        return given;
    }
    given.push(search_spec(&held));
    let mut held: HashMap<String, ToolSpec> =
        held.into_iter().map(|t| (t.name.clone(), t)).collect();
    given.extend(loaded.iter().filter_map(|name| held.remove(name)));
    given
}

/// The held tools called in `items` that are not loaded yet, in the order they were called.
pub(crate) fn called(items: &[Item], loaded: &[String], direct: &[String]) -> Vec<String> {
    let mut seen: HashSet<&str> = loaded.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for item in items {
        if let Item::ToolCall { name, .. } = item {
            if holdable(name, direct) && seen.insert(name.as_str()) {
                out.push(name.clone());
            }
        }
    }
    out
}

/// The server and the tool's own name of `mcp__<server>__<tool>`.
fn parts(name: &str) -> (&str, &str) {
    let rest = name.strip_prefix("mcp__").unwrap_or(name);
    rest.split_once("__").unwrap_or(("", rest))
}

/// The search as the model sees it, naming every held tool by server, so the model knows what there is and can
/// load a tool by its name. The list changes only when the servers' tools do.
fn search_spec(held: &[ToolSpec]) -> ToolSpec {
    let mut servers: Vec<(&str, Vec<&str>)> = Vec::new();
    for t in held {
        let (server, tool) = parts(&t.name);
        match servers.iter_mut().find(|(s, _)| *s == server) {
            Some((_, tools)) => tools.push(tool),
            None => servers.push((server, vec![tool])),
        }
    }
    let listed: Vec<String> = servers
        .iter()
        .map(|(server, tools)| format!("- {server}: {}", tools.join(", ")))
        .collect();
    ToolSpec {
        name: NAME.into(),
        description: format!(
            "Loads tools of the MCP servers that are not in your tool list yet, so that you can call them from your \
             next step, by their full names (mcp__<server>__<tool>). Their definitions are kept out until needed \
             because all of them together would fill your context. Search with a few words for what you want to \
             do, or give the names of the tools you want; the tools found are loaded and listed with what they do. \
             A loaded tool stays available for the rest of the session. Load what a task needs at once rather than \
             one search per step.\n\nTools you can load, by server:\n{}",
            listed.join("\n")
        ),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Words for what you want to do, or tool names (full, or the part after the server's name), separated by spaces or commas"},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "description": format!("The most tools to load; {DEFAULT_LIMIT} unless given")}
            },
            "required": ["query"]
        }),
    }
}

/// The tool in the session's registry, so that the permission checks and hooks find it as they find any tool. The
/// session runs it ([`Session::run_tool_search`]) and gives the model its description ([`declared`]).
pub struct ToolSearchTool;

#[async_trait::async_trait]
impl Tool for ToolSearchTool {
    fn spec(&self) -> ToolSpec {
        search_spec(&[])
    }
    fn kind(&self) -> codezal_protocol::ToolKind {
        codezal_protocol::ToolKind::Search
    }
    fn needs_permission(&self) -> bool {
        false
    }
    /// Calls that run alongside others go straight to their tool, and this one must reach the session.
    fn parallel(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        match args.get("query").and_then(Value::as_str) {
            Some(q) => format!("Find tools: {q}"),
            None => "Find tools".into(),
        }
    }
    async fn run(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput::error("tool_search calls are run by the session")
    }
}

/// English words too common to tell tools apart: nearly every description has them.
const COMMON: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "into", "is", "it",
    "its", "of", "on", "or", "that", "the", "this", "to", "with",
];

/// Words of a text for matching: lower case, split at anything not a letter or a digit and between the words of
/// `camelCase` and `snake_case` names, a plural's `s` taken off, without [`COMMON`] words.
fn words(text: &str) -> Vec<String> {
    let mut spaced = String::with_capacity(text.len() + 8);
    let mut prev_lower = false;
    for c in text.chars() {
        if c.is_uppercase() && prev_lower {
            spaced.push(' ');
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        spaced.push(c);
    }
    spaced
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !COMMON.contains(w))
        .map(|w| match w.strip_suffix('s') {
            Some(stem) if w.chars().count() > 3 && !w.ends_with("ss") => stem.to_string(),
            _ => w.to_string(),
        })
        .collect()
}

/// The words of a schema: its property names and every description in it.
fn schema_words(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (key, value) in map {
                match key.as_str() {
                    "description" | "title" => {
                        if let Value::String(s) = value {
                            out.extend(words(s));
                        }
                    }
                    "properties" => {
                        if let Value::Object(props) = value {
                            for (name, prop) in props {
                                out.extend(words(name));
                                schema_words(prop, out);
                            }
                        }
                    }
                    _ => schema_words(value, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|i| schema_words(i, out)),
        _ => {}
    }
}

/// The tools of `candidates` that `query` asks for, best first, at most `limit`. Tools named in the query come
/// first. The others are ranked by how many of the query's words they have, then by how rare those words are among
/// the candidates, a word in the tool's name counting [`NAME_WEIGHT`] times one in its description or schema.
pub(crate) fn find(query: &str, candidates: &[ToolSpec], limit: usize) -> Vec<String> {
    let given: Vec<String> = query
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut all_named = true;
    for w in &given {
        let mut any = false;
        for t in candidates {
            if t.name.to_lowercase() == *w || parts(&t.name).1.to_lowercase() == *w {
                any = true;
                if !out.contains(&t.name) {
                    out.push(t.name.clone());
                }
            }
        }
        all_named &= any;
    }
    // A query of names only asks for those tools.
    if all_named && !out.is_empty() {
        out.truncate(limit);
        return out;
    }
    let terms: Vec<String> = {
        let mut seen = HashSet::new();
        words(query)
            .into_iter()
            .filter(|w| seen.insert(w.clone()))
            .collect()
    };
    if terms.is_empty() || out.len() >= limit {
        out.truncate(limit);
        return out;
    }
    let docs: Vec<(String, HashSet<String>, HashMap<String, usize>)> = candidates
        .iter()
        .map(|t| {
            let (server, tool) = parts(&t.name);
            let name: HashSet<String> = words(tool).into_iter().chain(words(server)).collect();
            let mut text = words(&t.description);
            schema_words(&t.parameters, &mut text);
            let mut counts = HashMap::new();
            for w in text {
                *counts.entry(w).or_insert(0) += 1;
            }
            (t.name.clone(), name, counts)
        })
        .collect();
    let n = docs.len() as f64;
    let rarity: HashMap<&str, f64> = terms
        .iter()
        .map(|term| {
            let have = docs
                .iter()
                .filter(|(_, name, text)| name.contains(term) || text.contains_key(term))
                .count();
            (term.as_str(), (1.0 + n / (have as f64 + 1.0)).ln())
        })
        .collect();
    let mut scored: Vec<(usize, f64, usize, &str)> = docs
        .iter()
        .enumerate()
        .filter_map(|(i, (full, name, text))| {
            let mut matched = 0;
            let mut score = 0.0;
            for term in &terms {
                let in_name = if name.contains(term) {
                    NAME_WEIGHT
                } else {
                    0.0
                };
                // A word said again and again in a long description counts little more than said once.
                let in_text = text.get(term).map_or(0.0, |&c| 1.0 + (c as f64).ln());
                if in_name + in_text > 0.0 {
                    matched += 1;
                    score +=
                        rarity.get(term.as_str()).copied().unwrap_or(0.0) * (in_name + in_text);
                }
            }
            (matched > 0).then_some((matched, score, i, full.as_str()))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    for (_, _, _, name) in scored {
        if out.len() >= limit {
            break;
        }
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    out
}

impl Session {
    /// The tools a request declares, from `all` (what the provider can take), for a context window of `window`.
    pub(crate) fn declared_tools(
        &self,
        eng: &crate::Engine,
        all: Vec<ToolSpec>,
        window: u64,
    ) -> Vec<ToolSpec> {
        let loaded = self
            .loaded_tools
            .lock()
            .map(|l| l.clone())
            .unwrap_or_default();
        declared(
            all,
            &self.direct_tools,
            &loaded,
            window,
            eng.config.tool_search,
        )
    }

    /// Loads the held-back tools `items` call, so that every call the history holds is of a declared tool: a
    /// session opened again, or one whose tools were all declared before, may have called any of them.
    pub(crate) fn load_called(&self, items: &[Item]) {
        if let Ok(mut loaded) = self.loaded_tools.lock() {
            let more = called(items, &loaded, &self.direct_tools);
            loaded.extend(more);
        }
    }

    /// Runs a `tool_search` call: finds the held-back tools the query asks for and loads them.
    pub(crate) fn run_tool_search(&self, args: &Value) -> ToolOutput {
        let Some(query) = args
            .get("query")
            .and_then(Value::as_str)
            .filter(|q| !q.trim().is_empty())
        else {
            return ToolOutput::error(
                "Give a query: words for what you want to do, or tool names.",
            );
        };
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_LIMIT, |l| (l as usize).clamp(1, MAX_LIMIT));
        let specs = self.registry().specs();
        let Ok(mut loaded) = self.loaded_tools.lock() else {
            return ToolOutput::error("the session's tools could not be read");
        };
        let candidates: Vec<ToolSpec> = specs
            .into_iter()
            .filter(|t| holdable(&t.name, &self.direct_tools) && !loaded.contains(&t.name))
            .collect();
        let found = find(query, &candidates, limit);
        if found.is_empty() {
            return ToolOutput::ok(format!(
                "No tool that is not loaded yet matches \u{201c}{query}\u{201d}. The tools you can load are listed in \
                 tool_search's description: search with other words, or give a tool's name."
            ));
        }
        loaded.extend(found.iter().cloned());
        let lines: Vec<String> = found
            .iter()
            .filter_map(|name| candidates.iter().find(|t| &t.name == name))
            .map(|t| {
                let first = t
                    .description
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or_default()
                    .trim();
                let first: String = first.chars().take(200).collect();
                format!("- {}: {first}", t.name)
            })
            .collect();
        ToolOutput::ok(format!(
            "Loaded {} tool{}; you can call {} from your next step:\n{}",
            found.len(),
            if found.len() == 1 { "" } else { "s" },
            if found.len() == 1 { "it" } else { "them" },
            lines.join("\n")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str, props: &[&str]) -> ToolSpec {
        let properties: serde_json::Map<String, Value> = props
            .iter()
            .map(|p| ((*p).to_string(), json!({"type": "string"})))
            .collect();
        ToolSpec {
            name: name.into(),
            description: description.into(),
            parameters: json!({"type": "object", "properties": properties}),
        }
    }

    /// A server with many tools whose schemas are long, as some real ones are.
    fn fat_server(server: &str, n: usize) -> Vec<ToolSpec> {
        (0..n)
            .map(|i| {
                let mut t = tool(
                    &format!("mcp__{server}__op_{i}"),
                    "Does one thing of many.",
                    &["id"],
                );
                t.parameters["properties"]["notes"] =
                    json!({"type": "string", "description": "x ".repeat(2000)});
                t
            })
            .collect()
    }

    fn names(specs: &[ToolSpec]) -> Vec<&str> {
        specs.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn tools_are_held_back_only_when_they_would_fill_the_window() {
        let builtin = tool("read", "Read a file.", &["path"]);
        let mut all = vec![builtin.clone(), tool(NAME, "", &[])];
        all.extend(fat_server("big", 40));
        let window = 200_000;

        let given = declared(all.clone(), &[], &[], window, None);
        assert_eq!(
            names(&given),
            vec!["read", NAME],
            "the search stands for every held tool"
        );
        assert!(
            given[1].description.contains("- big: op_0, op_1"),
            "{}",
            given[1].description
        );

        // A small server is given whole, without the search.
        let small = vec![
            builtin.clone(),
            tool(NAME, "", &[]),
            tool("mcp__s__a", "A.", &[]),
        ];
        assert_eq!(
            names(&declared(small.clone(), &[], &[], window, None)),
            vec!["read", "mcp__s__a"]
        );
        // The config decides either way when it says.
        assert_eq!(
            names(&declared(small, &[], &[], window, Some(true))),
            vec!["read", NAME]
        );
        assert_eq!(
            declared(all.clone(), &[], &[], window, Some(false)).len(),
            41
        );
        let without_search: Vec<ToolSpec> =
            all.iter().filter(|t| t.name != NAME).cloned().collect();
        assert_eq!(
            declared(without_search, &[], &[], window, Some(true)).len(),
            41
        );

        // The client's direct tools stay, and the loaded ones come last in the order they were loaded.
        let loaded = vec!["mcp__big__op_7".to_string(), "mcp__big__op_2".to_string()];
        let given = declared(all, &["mcp__big__op_3".into()], &loaded, window, None);
        assert_eq!(
            names(&given),
            vec![
                "read",
                "mcp__big__op_3",
                NAME,
                "mcp__big__op_7",
                "mcp__big__op_2"
            ]
        );
    }

    #[test]
    fn tools_called_in_the_history_are_loaded_in_the_order_they_were_called() {
        let call = |name: &str| Item::ToolCall {
            call_id: name.into(),
            name: name.into(),
            arguments: "{}".into(),
        };
        let items = vec![
            call("mcp__g__send"),
            call("read"),
            call("mcp__g__find"),
            call("mcp__g__send"),
            call("mcp__d__keep"),
        ];
        assert_eq!(
            called(&items, &["mcp__g__find".into()], &["mcp__d__*".into()]),
            vec!["mcp__g__send".to_string()]
        );
    }

    #[test]
    fn a_search_finds_tools_by_name_and_by_what_they_do() {
        let tools = vec![
            tool(
                "mcp__mail__search_threads",
                "Search the mailbox for threads matching a query.",
                &["query"],
            ),
            tool(
                "mcp__mail__send_message",
                "Send an email message to recipients.",
                &["to", "subject", "body"],
            ),
            tool(
                "mcp__mail__create_draft",
                "Create a draft email without sending it.",
                &["to", "body"],
            ),
            tool(
                "mcp__calendar__create_event",
                "Create an event in a calendar.",
                &["start", "end", "title"],
            ),
            tool(
                "mcp__calendar__list_events",
                "List the events between two times.",
                &["start", "end"],
            ),
            tool(
                "mcp__drive__search_files",
                "Find files in the drive by name or contents.",
                &["query"],
            ),
        ];
        // What it does: the tool whose name says it comes first.
        assert_eq!(
            find("send an email", &tools, 2),
            vec!["mcp__mail__send_message", "mcp__mail__create_draft"]
        );
        assert_eq!(
            find("list calendar events", &tools, 5)[..2],
            ["mcp__calendar__list_events", "mcp__calendar__create_event"]
        );
        assert_eq!(
            find("searchFiles", &tools, 1),
            vec!["mcp__drive__search_files"]
        );
        // Names, full or the tool's own part, in the order given.
        assert_eq!(
            find("create_event, mcp__mail__search_threads", &tools, 5)[..2],
            ["mcp__calendar__create_event", "mcp__mail__search_threads"]
        );
        // Names alone ask for those tools only.
        assert_eq!(
            find("list_events", &tools, 5),
            vec!["mcp__calendar__list_events"]
        );
        // Words every description has do not match.
        assert!(find("the weather forecast for a city", &tools, 5).is_empty());
    }
}
