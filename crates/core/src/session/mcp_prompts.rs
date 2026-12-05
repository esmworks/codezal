//! The prompts a session's MCP servers offer, each a `/mcp:<server>:<prompt>` command, and how each server came up.

use std::sync::Arc;

use codezal_protocol::RpcError;
use codezal_providers::Part;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::Session;

/// How one of the session's MCP servers came up, for a client to show (`_meta.codezal.mcpServers`).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct McpServerState {
    pub name: String,
    /// `connected` or `failed`.
    pub state: &'static str,
    /// The tools of it the model was given.
    pub tools: usize,
    /// Why it failed, or what went wrong once it was connected (listing its tools).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A prompt an MCP server offers, as the command that asks for it.
pub struct McpPrompt {
    /// `mcp:<server>:<prompt>`, with anything but letters, digits, `-` and `_` made `_`, so it is one word.
    pub command: String,
    pub conn: Arc<codezal_tools::mcp::Connection>,
    pub def: codezal_tools::mcp::McpPromptDef,
}

impl McpPrompt {
    pub fn new(
        conn: Arc<codezal_tools::mcp::Connection>,
        def: codezal_tools::mcp::McpPromptDef,
    ) -> McpPrompt {
        let word = |s: &str| -> String {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        };
        McpPrompt {
            command: format!("mcp:{}:{}", word(&conn.name), word(&def.name)),
            conn,
            def,
        }
    }

    /// The prompt's arguments from what follows the command; see [`prompt_arguments`].
    pub fn arguments(&self, text: &str) -> Result<serde_json::Map<String, Value>, String> {
        prompt_arguments(&self.command, &self.def, text)
    }

    /// The arguments as a hint: `<required> [optional]`, or "no arguments".
    pub fn usage(&self) -> String {
        prompt_usage(&self.def)
    }
}

/// A prompt's arguments from the text after `/command`: `name=value` words fill arguments by name, and the rest of
/// the text fills the others in order, the last of them taking all that is left. A required argument left without
/// a value is an error that names it.
fn prompt_arguments(
    command: &str,
    def: &codezal_tools::mcp::McpPromptDef,
    text: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut out = serde_json::Map::new();
    let mut rest: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        match word.split_once('=') {
            Some((k, v)) if def.arguments.iter().any(|a| a.name == k) => {
                out.insert(k.to_string(), Value::String(v.to_string()));
            }
            _ => rest.push(word),
        }
    }
    let open: Vec<&codezal_tools::mcp::McpPromptArg> = def
        .arguments
        .iter()
        .filter(|a| !out.contains_key(&a.name))
        .collect();
    for (i, a) in open.iter().enumerate() {
        if rest.is_empty() {
            break;
        }
        let value = if i + 1 == open.len() {
            std::mem::take(&mut rest).join(" ")
        } else {
            rest.remove(0).to_string()
        };
        out.insert(a.name.clone(), Value::String(value));
    }
    if !rest.is_empty() {
        return Err(format!(
            "/{command} takes {}; `{}` is left over",
            prompt_usage(def),
            rest.join(" ")
        ));
    }
    let missing: Vec<&str> = def
        .arguments
        .iter()
        .filter(|a| a.required && !out.contains_key(&a.name))
        .map(|a| a.name.as_str())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "/{command} needs {}: {}",
            missing.join(", "),
            prompt_usage(def)
        ));
    }
    Ok(out)
}

fn prompt_usage(def: &codezal_tools::mcp::McpPromptDef) -> String {
    if def.arguments.is_empty() {
        return "no arguments".into();
    }
    def.arguments
        .iter()
        .map(|a| {
            if a.required {
                format!("<{}>", a.name)
            } else {
                format!("[{}]", a.name)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Session {
    /// Replaces a `/mcp:<server>:<prompt> [arguments]` message with the messages the server writes for it.
    pub(super) async fn expand_mcp_prompt(
        &self,
        parts: &mut [Part],
        cancel: &CancellationToken,
    ) -> Result<(), RpcError> {
        // A subagent's task comes from a model, not from the person, and is taken as it is written.
        if self.parent.is_some() {
            return Ok(());
        }
        let Some(Part::Text { text }) = parts.first_mut() else {
            return Ok(());
        };
        let Some(line) = text.trim_start().strip_prefix("/mcp:") else {
            return Ok(());
        };
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let command = format!("mcp:{word}");
        let found = self.mcp_prompts.lock().ok().and_then(|all| {
            all.iter()
                .find(|p| p.command == command)
                .map(|p| (p.conn.clone(), p.def.clone(), p.arguments(rest)))
        });
        let Some((conn, def, arguments)) = found else {
            return Err(RpcError::invalid_params(format!(
                "no MCP server of this session offers /{command}"
            )));
        };
        let arguments = arguments.map_err(RpcError::invalid_params)?;
        let got = tokio::select! {
            r = conn.get_prompt(&def.name, &arguments) => r,
            _ = cancel.cancelled() => return Err(RpcError::invalid_request("cancelled")),
        };
        match got {
            Ok(expanded) if expanded.trim().is_empty() => Err(RpcError::invalid_params(format!(
                "/{command} gave an empty prompt"
            ))),
            Ok(expanded) => {
                *text = expanded;
                Ok(())
            }
            Err(e) => Err(RpcError::invalid_params(format!(
                "/{command} failed: {e:#}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompts_arguments_come_by_name_then_in_order() {
        use codezal_tools::mcp::{McpPromptArg, McpPromptDef};
        let arg = |name: &str, required| McpPromptArg {
            name: name.into(),
            description: String::new(),
            required,
        };
        let def = McpPromptDef {
            name: "review".into(),
            description: String::new(),
            arguments: vec![arg("file", true), arg("focus", false)],
        };
        let args = |text| prompt_arguments("mcp:s:review", &def, text);
        let got = args("a.rs look at the errors").unwrap();
        assert_eq!(got["file"], "a.rs");
        assert_eq!(got["focus"], "look at the errors");
        let got = args("focus=speed b.rs").unwrap();
        assert_eq!(
            (got["file"].as_str(), got["focus"].as_str()),
            (Some("b.rs"), Some("speed"))
        );
        assert_eq!(
            args("").unwrap_err(),
            "/mcp:s:review needs file: <file> [focus]"
        );
        let none = McpPromptDef {
            arguments: vec![],
            ..def.clone()
        };
        assert!(prompt_arguments("mcp:s:x", &none, "extra")
            .unwrap_err()
            .contains("left over"));
        assert!(prompt_arguments("mcp:s:x", &none, "").unwrap().is_empty());
    }
}
