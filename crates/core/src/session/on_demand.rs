//! MCP tools given to the model when it needs them. Every tool's definition goes with every request, and MCP servers
//! can bring hundreds of tools with long schemas: a handful of servers filled more than half of a 200k window before
//! the conversation began. Compaction could not help, as it shortens the history and not the tool list, so every
//! call summarised again and freed almost nothing.
//!
//! So once the MCP tools would take more than [`HOLD_TOKENS`], or a tenth of a smaller window, they are held back. The model gets [`NAME`] instead,
//! whose description names every held tool, and [`CALL`]. A search gives the definitions of the tools it finds in
//! its result, and the model runs one with [`CALL`], giving its name and arguments. The session turns that call into
//! a call of the tool itself before announcing it ([`unwrap_call`]), so the permission checks, hooks, titles and the
//! client see the tool, while the history keeps the call as the model made it.
//!
//! The declared tools stay the same for the whole session: a provider caches a request's start, which begins with
//! the tool list, and a list that changed would make it write the whole context to its cache again. The one
//! exception is a held tool the history calls by its own name, as a session from before this did: it is declared,
//! so that every call in the history is of a declared tool.
//!
//! A client names the tools that are always given (`_meta.codezal.directTools`, patterns like `enabledTools`): the
//! few a session uses all the time are cheaper declared than searched for each time.

use std::collections::{HashMap, HashSet};

use codezal_providers::{Item, ToolSpec};
use codezal_tools::{Registry, Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};

use super::Session;

/// The name of the search for held tools.
pub const NAME: &str = "tool_search";

/// The name of the tool that runs a held tool.
pub const CALL: &str = "call_tool";

/// About how many tokens the MCP tools may take before they are held back: every request pays for its tool
/// definitions, however large the window. A small window holds them back sooner, from [`SHARE_PERCENT`] of it.
pub const HOLD_TOKENS: u64 = 20_000;
pub const SHARE_PERCENT: u64 = 10;

/// How many tools a search gives unless it asks for another number, and the most it may ask for.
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
/// session has it. `setting` is the config's `toolSearch`: unset, the MCP tools are held back once they would take
/// more than [`HOLD_TOKENS`], or [`SHARE_PERCENT`] of a smaller `window`. `called` are held tools the history calls
/// by their own names, in the order called.
pub(crate) fn declared(
    all: Vec<ToolSpec>,
    direct: &[String],
    called: &[String],
    window: u64,
    setting: Option<bool>,
) -> Vec<ToolSpec> {
    // A session without the search (a subagent whose agent names its tools) gets every tool it has.
    if !all.iter().any(|t| t.name == NAME) {
        return all;
    }
    let (held, mut given): (Vec<ToolSpec>, Vec<ToolSpec>) = all
        .into_iter()
        .filter(|t| t.name != NAME && t.name != CALL)
        .partition(|t| holdable(&t.name, direct));
    let hold = match setting {
        Some(on) => on,
        None => {
            let size = serde_json::to_string(&held).map_or(0, |t| crate::compact::text_tokens(&t));
            size as u64 > HOLD_TOKENS.min(window * SHARE_PERCENT / 100)
        }
    };
    if held.is_empty() || !hold {
        given.extend(held);
        return given;
    }
    given.push(search_spec(&held));
    given.push(call_spec());
    let mut held: HashMap<String, ToolSpec> =
        held.into_iter().map(|t| (t.name.clone(), t)).collect();
    given.extend(called.iter().filter_map(|name| held.remove(name)));
    given
}

/// The held tools called by their own names in `items` that are not in `known` yet, in the order they were called.
pub(crate) fn called(items: &[Item], known: &[String], direct: &[String]) -> Vec<String> {
    let mut seen: HashSet<&str> = known.iter().map(String::as_str).collect();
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

/// The tool a [`CALL`] call runs and its arguments, when it names a held tool the session has; otherwise the call
/// as it is, which [`CallTool`] answers with why it did not run.
pub(crate) fn unwrap_call(
    registry: &Registry,
    direct: &[String],
    name: &str,
    arguments: &str,
) -> (String, String) {
    let same = || (name.to_string(), arguments.to_string());
    if name != CALL {
        return same();
    }
    let Ok(args) = serde_json::from_str::<Value>(arguments) else {
        return same();
    };
    let Some(target) = args.get("name").and_then(Value::as_str) else {
        return same();
    };
    if !holdable(target, direct) || registry.get(target).is_none() {
        return same();
    }
    let inner = match args.get("arguments") {
        None | Some(Value::Null) => json!({}),
        // Some models give the arguments as JSON text.
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or(json!({})),
        Some(v) => v.clone(),
    };
    (target.to_string(), inner.to_string())
}

/// The server and the tool's own name of `mcp__<server>__<tool>`.
fn parts(name: &str) -> (&str, &str) {
    let rest = name.strip_prefix("mcp__").unwrap_or(name);
    rest.split_once("__").unwrap_or(("", rest))
}

/// The search as the model sees it, naming every held tool by server, so the model knows what there is and can
/// ask for a tool by its name. The list changes only when the servers' tools do.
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
            "Finds tools of the MCP servers, which are not in your tool list because all of them together would \
             fill your context, and gives what they do and the arguments they take. Run one with {CALL}. Search \
             with a few words for what you want to do, or give the names of the tools you want. Find what a task \
             needs at once rather than one search per step; a tool found earlier in this conversation can be run \
             again without searching.\n\nTools you can find, by server:\n{}",
            listed.join("\n")
        ),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Words for what you want to do, or tool names (full, or the part after the server's name), separated by spaces or commas"},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "description": format!("The most tools to give; {DEFAULT_LIMIT} unless given")}
            },
            "required": ["query"]
        }),
    }
}

/// The tool that runs a held tool, as the model sees it.
fn call_spec() -> ToolSpec {
    ToolSpec {
        name: CALL.into(),
        description: format!(
            "Runs a tool of an MCP server that {NAME} found, as if it were in your tool list: give its full name \
             (mcp__<server>__<tool>) and its arguments as its parameters describe. Its permission checks are the \
             tool's own."
        ),
        parameters: json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "The tool's full name, as tool_search gave it"},
                "arguments": {"type": "object", "description": "The tool's arguments"}
            },
            "required": ["name", "arguments"]
        }),
    }
}

/// The search in the session's registry, so that the permission checks and hooks find it as they find any tool.
/// The session runs it ([`Session::run_tool_search`]) and gives the model its description ([`declared`]).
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

/// [`CALL`] in the session's registry. A call naming a held tool never reaches it, as [`unwrap_call`] turns it into
/// a call of that tool; it answers the others.
pub struct CallTool;

#[async_trait::async_trait]
impl Tool for CallTool {
    fn spec(&self) -> ToolSpec {
        call_spec()
    }
    fn kind(&self) -> codezal_protocol::ToolKind {
        codezal_protocol::ToolKind::Other
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        match args.get("name").and_then(Value::as_str) {
            Some(n) => format!("Run {n}"),
            None => "Run a tool".into(),
        }
    }
    async fn run(&self, args: Value, _ctx: &ToolContext) -> ToolOutput {
        let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
        ToolOutput::error(format!(
            "There is no tool `{name}` to run with {CALL}: give the full name of a tool {NAME} found \
             (mcp__<server>__<tool>). Tools in your tool list are called directly."
        ))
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
        let called = self
            .called_tools
            .lock()
            .map(|l| l.clone())
            .unwrap_or_default();
        declared(
            all,
            &self.direct_tools,
            &called,
            window,
            eng.config.tool_search,
        )
    }

    /// Notes the held tools `items` call by their own names, so that every call the history holds is of a declared
    /// tool. They stay noted, so the tool list does not shrink after a compaction.
    pub(crate) fn note_called(&self, items: &[Item]) {
        if let Ok(mut known) = self.called_tools.lock() {
            let more = called(items, &known, &self.direct_tools);
            known.extend(more);
        }
    }

    /// Runs a `tool_search` call: gives the held tools the query asks for, with their arguments.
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
        let candidates: Vec<ToolSpec> = self
            .registry()
            .specs()
            .into_iter()
            .filter(|t| holdable(&t.name, &self.direct_tools))
            .collect();
        let found = find(query, &candidates, limit);
        if found.is_empty() {
            return ToolOutput::ok(format!(
                "No tool matches \u{201c}{query}\u{201d}. The tools there are are listed in tool_search's \
                 description: search with other words, or give a tool's name."
            ));
        }
        let parts: Vec<String> = found
            .iter()
            .filter_map(|name| candidates.iter().find(|t| &t.name == name))
            .map(|t| {
                format!(
                    "## {}\n{}\nArguments (JSON Schema): {}",
                    t.name,
                    t.description.trim(),
                    t.parameters
                )
            })
            .collect();
        ToolOutput::ok(format!(
            "Found {} tool{}. Run one with {CALL}, giving its name and its arguments:\n\n{}",
            found.len(),
            if found.len() == 1 { "" } else { "s" },
            parts.join("\n\n")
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
    fn tools_are_held_back_once_they_are_many() {
        let builtin = tool("read", "Read a file.", &["path"]);
        let mut all = vec![builtin.clone(), tool(NAME, "", &[]), tool(CALL, "", &[])];
        all.extend(fat_server("big", 40));

        let given = declared(all.clone(), &[], &[], 1_000_000, None);
        assert_eq!(
            names(&given),
            vec!["read", NAME, CALL],
            "the search and the call stand for every held tool"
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
            tool(CALL, "", &[]),
            tool("mcp__s__a", "A.", &[]),
        ];
        assert_eq!(
            names(&declared(small.clone(), &[], &[], 1_000_000, None)),
            vec!["read", "mcp__s__a"]
        );
        // The config decides either way when it says.
        assert_eq!(
            names(&declared(small, &[], &[], 1_000_000, Some(true))),
            vec!["read", NAME, CALL]
        );
        assert_eq!(
            declared(all.clone(), &[], &[], 1_000_000, Some(false)).len(),
            41
        );
        let without_search: Vec<ToolSpec> =
            all.iter().filter(|t| t.name != NAME).cloned().collect();
        assert_eq!(
            declared(without_search, &[], &[], 1_000_000, Some(true)).len(),
            42
        );

        // The client's direct tools stay, and those the history calls by name come last in the order called.
        let called = vec!["mcp__big__op_7".to_string(), "mcp__big__op_2".to_string()];
        let given = declared(
            all.clone(),
            &["mcp__big__op_3".into()],
            &called,
            1_000_000,
            None,
        );
        assert_eq!(
            names(&given),
            vec![
                "read",
                "mcp__big__op_3",
                NAME,
                CALL,
                "mcp__big__op_7",
                "mcp__big__op_2"
            ]
        );
        // A few small tools are given whole on a large window, and held back on a small one.
        let mut some = vec![builtin.clone(), tool(NAME, "", &[]), tool(CALL, "", &[])];
        some.extend(fat_server("mid", 3));
        assert_eq!(declared(some.clone(), &[], &[], 1_000_000, None).len(), 4);
        assert_eq!(
            names(&declared(some, &[], &[], 16_000, None)),
            vec!["read", NAME, CALL]
        );
    }

    #[test]
    fn tools_called_by_name_in_the_history_are_noted_in_the_order_they_were_called() {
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

    /// A tool of an MCP server, as far as the registry needs one.
    struct Held;

    #[async_trait::async_trait]
    impl Tool for Held {
        fn spec(&self) -> ToolSpec {
            tool("mcp__shop__send", "Send.", &["to"])
        }
        fn kind(&self) -> codezal_protocol::ToolKind {
            codezal_protocol::ToolKind::Other
        }
        fn needs_permission(&self) -> bool {
            true
        }
        fn title(&self, _args: &Value) -> String {
            "Send".into()
        }
        async fn run(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
            ToolOutput::ok("sent")
        }
    }

    #[test]
    fn a_call_of_a_held_tool_becomes_a_call_of_the_tool() {
        let mut registry = Registry::default();
        registry.add(std::sync::Arc::new(CallTool));
        registry.add(std::sync::Arc::new(Held));
        let held = |name: &str, args: &str| unwrap_call(&registry, &[], name, args);
        let (name, args) = held(CALL, r#"{"name":"mcp__shop__send","arguments":{"to":"a"}}"#);
        assert_eq!(name, "mcp__shop__send");
        assert_eq!(
            serde_json::from_str::<Value>(&args).unwrap(),
            json!({"to": "a"})
        );
        // Arguments given as JSON text, or none.
        let (_, args) = held(
            CALL,
            r#"{"name":"mcp__shop__send","arguments":"{\"to\":\"b\"}"}"#,
        );
        assert_eq!(
            serde_json::from_str::<Value>(&args).unwrap(),
            json!({"to": "b"})
        );
        let (_, args) = held(CALL, r#"{"name":"mcp__shop__send"}"#);
        assert_eq!(args, "{}");
        // A direct tool is declared, so it is called by its own name.
        assert_eq!(
            unwrap_call(
                &registry,
                &["mcp__shop__*".into()],
                CALL,
                r#"{"name":"mcp__shop__send"}"#
            )
            .0,
            CALL
        );
        // Not a held tool the session has: left as it is, for CallTool to answer.
        assert_eq!(
            held(CALL, r#"{"name":"mcp__x__y","arguments":{}}"#),
            (
                CALL.to_string(),
                r#"{"name":"mcp__x__y","arguments":{}}"#.to_string()
            )
        );
        assert_eq!(held("read", "{}"), ("read".to_string(), "{}".to_string()));
        assert_eq!(held(CALL, "not json").0, CALL);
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
