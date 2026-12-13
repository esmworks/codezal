//! The memory as an MCP server on stdin and stdout (`codezal memory mcp --cwd <folder>`), for an ACP agent that
//! takes no text for its system prompt: a front end lists it in the session's `mcpServers`, which every ACP agent
//! starts, and the agent keeps the same notes as Codezal's own with its tools. The rules and both indexes are in
//! the server's instructions and, for an agent that does not show those, in the tools' descriptions. The notes are
//! written with [`memory::save`] and [`memory::remove`], so the indexes stay right whichever agent wrote them.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::memory::{self, Scope};

/// The MCP version answered when the client asks for none.
const VERSION: &str = "2025-06-18";

pub struct Server {
    home: PathBuf,
    cwd: PathBuf,
    /// `"memory": false` in the configuration: no tools and no instructions.
    on: bool,
}

#[derive(Deserialize)]
struct Save {
    scope: Scope,
    file: Option<String>,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    body: String,
}

#[derive(Deserialize)]
struct Pick {
    scope: Scope,
    file: String,
}

impl Server {
    pub fn new(home: &Path, cwd: &Path, on: bool) -> Server {
        Server {
            home: home.to_path_buf(),
            cwd: cwd.to_path_buf(),
            on,
        }
    }

    /// Answers requests, one JSON-RPC message a line, until the input ends.
    pub fn serve(&self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(answer) = self.answer(&line) {
                writeln!(output, "{answer}")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// The answer to one message; `None` for a notification.
    fn answer(&self, line: &str) -> Option<Value> {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            return Some(error(Value::Null, -32700, "not JSON"));
        };
        let id = msg.get("id")?.clone();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(VERSION),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "codezal-memory", "version": env!("CARGO_PKG_VERSION")},
                "instructions": if self.on { memory::tools_section(&self.home, &self.cwd) } else { String::new() },
            }),
            "ping" => json!({}),
            "tools/list" => json!({"tools": if self.on { self.tools() } else { Vec::new() }}),
            "tools/call" => self.call(&params),
            _ => return Some(error(id, -32601, &format!("no method `{method}`"))),
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn tools(&self) -> Vec<Value> {
        let scope = json!({
            "type": "string",
            "enum": ["global", "project"],
            "description": "global: notes for every project (the user, how they work); project: notes for this project",
        });
        let file = json!({"type": "string", "description": "The note's file name, as its index line gives it"});
        vec![
            json!({
                "name": "memory_save",
                "description": format!(
                    "Saves a note in the memory the user keeps across sessions and agents, and its line in the \
                     index; with `file`, changes that note.\n\n{}",
                    memory::tools_section(&self.home, &self.cwd)
                ),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "scope": scope,
                        "file": file,
                        "name": {"type": "string"},
                        "description": {"type": "string", "description": "One line: what the note is about, for the index"},
                        "type": {"type": "string", "enum": memory::TYPES},
                        "body": {"type": "string", "description": "The fact; for feedback and project notes, why and how to apply it"},
                    },
                    "required": ["scope", "name", "description", "type", "body"],
                },
            }),
            json!({
                "name": "memory_read",
                "description": "Reads a note of the memory whose index line is relevant to the task.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"scope": scope, "file": file},
                    "required": ["scope", "file"],
                },
            }),
            json!({
                "name": "memory_remove",
                "description": "Deletes a note of the memory that turned out wrong, and its index line.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"scope": scope, "file": file},
                    "required": ["scope", "file"],
                },
            }),
        ]
    }

    /// A tool's result: its text, marked as an error when it failed.
    fn call(&self, params: &Value) -> Value {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let args = params.get("arguments").cloned().unwrap_or(json!({}));
        let done = if !self.on {
            Err("the memory is off in Codezal's configuration".to_string())
        } else {
            match name {
                "memory_save" => self.save(args),
                "memory_read" => self.read(args),
                "memory_remove" => self.remove(args),
                _ => Err(format!("no tool `{name}`")),
            }
        };
        let (text, failed) = match done {
            Ok(t) => (t, false),
            Err(e) => (e, true),
        };
        json!({"content": [{"type": "text", "text": text}], "isError": failed})
    }

    fn dir(&self, scope: Scope) -> PathBuf {
        memory::dir(&self.home, &self.cwd, scope)
    }

    fn save(&self, args: Value) -> Result<String, String> {
        let a: Save = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let note = memory::save(
            &self.dir(a.scope),
            a.file.as_deref(),
            &a.name,
            &a.description,
            &a.kind,
            &a.body,
        )
        .map_err(|e| format!("{e:#}"))?;
        Ok(format!("Saved as {}.", note.file))
    }

    fn read(&self, args: Value) -> Result<String, String> {
        let a: Pick = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let note = memory::notes(&self.dir(a.scope))
            .into_iter()
            .find(|n| n.file == a.file)
            .ok_or_else(|| format!("no note `{}`", a.file))?;
        Ok(format!(
            "{} ({}): {}\n\n{}",
            note.name, note.kind, note.description, note.body
        ))
    }

    fn remove(&self, args: Value) -> Result<String, String> {
        let a: Pick = serde_json::from_value(args).map_err(|e| e.to_string())?;
        memory::remove(&self.dir(a.scope), &a.file).map_err(|e| format!("{e:#}"))?;
        Ok(format!("Removed {}.", a.file))
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(server: &Server, lines: &[Value]) -> Vec<Value> {
        let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let mut out = Vec::new();
        server.serve(input.as_bytes(), &mut out).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn call(id: i64, name: &str, arguments: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
    }

    #[test]
    fn an_agent_saves_reads_and_removes_notes_with_its_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, cwd) = (tmp.path().join("home"), tmp.path().join("proj"));
        std::fs::create_dir_all(&cwd).unwrap();
        let server = Server::new(&home, &cwd, true);
        let save = json!({"scope": "global", "name": "Speaks Turkish", "description": "answer in Turkish", "type": "user", "body": "Always."});
        let out = run(
            &server,
            &[
                json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                call(2, "memory_save", save),
                call(
                    3,
                    "memory_read",
                    json!({"scope": "global", "file": "speaks-turkish.md"}),
                ),
                json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
                call(
                    5,
                    "memory_remove",
                    json!({"scope": "global", "file": "speaks-turkish.md"}),
                ),
                call(
                    6,
                    "memory_read",
                    json!({"scope": "global", "file": "../x.md"}),
                ),
            ],
        );
        // The notification has no answer.
        assert_eq!(out.len(), 6);
        assert_eq!(out[0]["result"]["protocolVersion"], "2025-03-26");
        assert!(out[0]["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("memory_save"));
        assert_eq!(
            out[1]["result"]["content"][0]["text"],
            "Saved as speaks-turkish.md."
        );
        assert_eq!(
            out[2]["result"]["content"][0]["text"],
            "Speaks Turkish (user): answer in Turkish\n\nAlways."
        );
        // The tools list, read after the save, carries the index.
        let tools = out[3]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 3);
        assert!(tools[0]["description"]
            .as_str()
            .unwrap()
            .contains("- [Speaks Turkish](speaks-turkish.md) — answer in Turkish"));
        assert_eq!(out[4]["result"]["isError"], false);
        assert!(!memory::dir(&home, &cwd, Scope::Global)
            .join("speaks-turkish.md")
            .exists());
        assert_eq!(out[5]["result"]["isError"], true);
    }

    #[test]
    fn with_the_memory_off_it_offers_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let server = Server::new(tmp.path(), tmp.path(), false);
        let out = run(
            &server,
            &[
                json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
                json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
                call(
                    3,
                    "memory_save",
                    json!({"scope": "global", "name": "n", "type": "user"}),
                ),
                json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"}),
            ],
        );
        assert_eq!(out[0]["result"]["instructions"], "");
        assert_eq!(out[1]["result"]["tools"], json!([]));
        assert_eq!(out[2]["result"]["isError"], true);
        assert_eq!(out[3]["error"]["code"], -32601);
        assert!(!tmp.path().join("memory").exists());
    }
}
