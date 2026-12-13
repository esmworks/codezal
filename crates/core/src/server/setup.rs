//! What a client's settings show of what sessions start with: the MCP servers (`_codezal/mcp/*`) and the subagents
//! the model can hand work to (`_codezal/agents`). A server's variables and headers are named, never sent.
//!
//! Signing in to a server stays with `codezal mcp login`: it talks to the person on the terminal, which over ACP is
//! the protocol's own channel.

use std::path::PathBuf;

use codezal_protocol::method::{AGENTS, MCP_ADD, MCP_LIST, MCP_LOGOUT, MCP_REMOVE};
use codezal_protocol::RpcError;
use serde_json::{json, Map, Value};

use crate::{agents, mcp_auth, mcp_clients, mcp_file, Engine};

/// Answers one of the methods above; `None` for any other method.
pub(super) fn handle(
    engine: &Engine,
    method: &str,
    params: &Value,
) -> Option<Result<Value, RpcError>> {
    Some(match method {
        MCP_LIST => Ok(list(engine, params)),
        MCP_ADD => add(engine, params),
        MCP_REMOVE => remove(engine, params),
        MCP_LOGOUT => name(params).and_then(|name| {
            mcp_auth::logout(engine.home(), &name)
                .map(|out| json!({ "signedOut": out }))
                .map_err(|e| RpcError::internal(format!("{e:#}")))
        }),
        AGENTS => Ok(agents_in(engine, params)),
        _ => return None,
    })
}

/// The folder asked about, else the agent's own.
fn cwd(params: &Value) -> PathBuf {
    params
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

fn name(params: &Value) -> Result<String, RpcError> {
    params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| RpcError::invalid_params("name is required"))
}

fn list(engine: &Engine, params: &Value) -> Value {
    let home = engine.home();
    let signed_in = mcp_auth::signed_in(home);
    let own_apps = mcp_clients::named(home);
    let servers: Vec<Value> = mcp_file::list(home, &cwd(params))
        .into_iter()
        .map(|l| {
            json!({
                "name": l.name,
                "from": l.from,
                "what": l.what,
                "notUsed": l.not_used,
                "secrets": l.secrets,
                "signedIn": signed_in.contains(&l.name),
                "ownApp": own_apps.contains(&l.name),
                "removable": l.from == mcp_file::FILE,
            })
        })
        .collect();
    json!({ "servers": servers })
}

fn add(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let name = name(params)?;
    let invalid = |why: &str| Err(RpcError::invalid_params(why));
    let pairs = |key: &str| -> Option<Map<String, Value>> {
        params
            .get(key)
            .and_then(Value::as_object)
            .filter(|m| !m.is_empty())
            .cloned()
    };
    let command: Vec<String> = params
        .get("command")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let url = params
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty());
    let entry = match (url, command.split_first()) {
        (Some(_), Some(_)) => return invalid("give a program or a url, not both"),
        (None, None) => return invalid("give a program or a url"),
        (Some(url), None) => {
            if pairs("env").is_some() {
                return invalid("variables are for a program; an endpoint takes headers");
            }
            let mut v = json!({ "url": url });
            if let (Some(h), Some(fields)) = (pairs("headers"), v.as_object_mut()) {
                fields.insert("headers".to_string(), Value::Object(h));
            }
            v
        }
        (None, Some((program, args))) => {
            if pairs("headers").is_some() {
                return invalid("headers are for an endpoint; a program takes variables");
            }
            let mut v = json!({ "command": program });
            if let Some(fields) = v.as_object_mut() {
                if !args.is_empty() {
                    fields.insert("args".to_string(), json!(args));
                }
                if let Some(e) = pairs("env") {
                    fields.insert("env".to_string(), Value::Object(e));
                }
            }
            v
        }
    };
    let app = own_app(engine, params, url)?;
    let replace = params.get("replace").and_then(Value::as_bool) == Some(true);
    mcp_file::add(engine.home(), &name, entry, replace)
        .map_err(|e| RpcError::invalid_params(format!("{e:#}")))?;
    if let Some(app) = app {
        mcp_clients::set(engine.home(), &name, app)
            .map_err(|e| RpcError::internal(format!("{e:#}")))?;
    }
    Ok(json!({}))
}

/// The OAuth app of the person's own that `oauthClient` gives for a server added at a url: the app itself, or
/// `{sameAs, scope?}`, the app kept for another server (one app serves several of a company's servers) with this
/// server's scope.
fn own_app(
    engine: &Engine,
    params: &Value,
    url: Option<&str>,
) -> Result<Option<mcp_clients::Client>, RpcError> {
    let Some(v) = params.get("oauthClient").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let Some(url) = url else {
        return Err(RpcError::invalid_params(
            "an OAuth app is for a server at a url",
        ));
    };
    let app = match v.get("sameAs").and_then(Value::as_str) {
        Some(other) => {
            let mut app = mcp_clients::get(engine.home(), other).ok_or_else(|| {
                RpcError::invalid_params(format!("`{other}` has no OAuth app kept"))
            })?;
            app.scope = v.get("scope").and_then(Value::as_str).map(str::to_string);
            app.checked()
        }
        None => mcp_clients::Client::from_params(v),
    };
    app.map(|mut app| {
        app.url = Some(url.to_string());
        Some(app)
    })
    .map_err(|e| RpcError::invalid_params(format!("{e:#}")))
}

fn remove(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let name = name(params)?;
    match mcp_file::remove(engine.home(), &name) {
        Ok(true) => {
            // The server's app and sign-in go with it; a server added again under the name gets its own.
            mcp_clients::remove(engine.home(), &name)
                .and_then(|_| mcp_auth::logout(engine.home(), &name))
                .map_err(|e| RpcError::internal(format!("{e:#}")))?;
            Ok(json!({}))
        }
        Ok(false) => Err(RpcError::invalid_params(format!(
            "`{name}` was not added here; a server in config.json or .mcp.json is removed there"
        ))),
        Err(e) => Err(RpcError::internal(format!("{e:#}"))),
    }
}

fn agents_in(engine: &Engine, params: &Value) -> Value {
    let list: Vec<Value> = agents::agents(&cwd(params), engine.home())
        .into_iter()
        .map(|a| {
            json!({
                "name": a.name,
                "description": a.description,
                "model": a.model,
                "tools": a.tools,
                "path": a.path.map(|p| p.display().to_string()),
            })
        })
        .collect();
    json!({ "agents": list })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(home: &std::path::Path) -> std::sync::Arc<Engine> {
        let file: crate::config::FileConfig = serde_json::from_str("{}").unwrap();
        let stored = crate::config::Stored::default();
        let config = crate::Config::from_parts_with(home, file, &|_| None, &stored).unwrap();
        Engine::new(config, None).unwrap()
    }

    #[test]
    fn a_server_added_is_listed_without_its_values_and_can_be_removed() {
        let home = tempfile::tempdir().unwrap();
        let e = engine(home.path());
        let cwd = json!({ "cwd": home.path() });
        handle(
            &e,
            MCP_ADD,
            &json!({"name": "docs", "url": "https://example.com/mcp", "headers": {"X-Key": "secret-value"}}),
        )
        .unwrap()
        .unwrap();
        let listed = handle(&e, MCP_LIST, &cwd).unwrap().unwrap();
        let text = listed.to_string();
        assert!(!text.contains("secret-value"), "{text}");
        let s = &listed["servers"][0];
        assert_eq!(s["name"], "docs");
        assert_eq!(s["secrets"], json!(["X-Key"]));
        assert_eq!(s["removable"], true);
        handle(&e, MCP_REMOVE, &json!({"name": "docs"}))
            .unwrap()
            .unwrap();
        let listed = handle(&e, MCP_LIST, &cwd).unwrap().unwrap();
        assert_eq!(listed["servers"], json!([]));
        assert!(handle(&e, MCP_REMOVE, &json!({"name": "docs"}))
            .unwrap()
            .is_err());
    }

    #[test]
    fn a_server_needs_a_program_or_an_address_and_the_right_kind_of_values() {
        let home = tempfile::tempdir().unwrap();
        let e = engine(home.path());
        assert!(handle(&e, MCP_ADD, &json!({"name": "x"})).unwrap().is_err());
        let both = json!({"name": "x", "url": "https://e", "command": ["npx", "y"]});
        assert!(handle(&e, MCP_ADD, &both).unwrap().is_err());
        let wrong = json!({"name": "x", "command": ["npx"], "headers": {"A": "b"}});
        assert!(handle(&e, MCP_ADD, &wrong).unwrap().is_err());
        let ok = json!({"name": "x", "command": ["npx", "-y", "srv"], "env": {"TOKEN": "t"}});
        handle(&e, MCP_ADD, &ok).unwrap().unwrap();
    }

    #[test]
    fn an_own_oauth_app_is_kept_unlisted_shared_and_removed_with_its_server() {
        let home = tempfile::tempdir().unwrap();
        let e = engine(home.path());
        let gmail = json!({"name": "gmail", "url": "https://gmailmcp.googleapis.com/mcp/v1",
            "oauthClient": {"clientId": "app-id", "clientSecret": "app-secret", "scope": "mail"}});
        handle(&e, MCP_ADD, &gmail).unwrap().unwrap();
        let drive = json!({"name": "drive", "url": "https://drivemcp.googleapis.com/mcp/v1",
            "oauthClient": {"sameAs": "gmail", "scope": "drive"}});
        handle(&e, MCP_ADD, &drive).unwrap().unwrap();
        let listed = handle(&e, MCP_LIST, &json!({ "cwd": home.path() }))
            .unwrap()
            .unwrap();
        let text = listed.to_string();
        assert!(
            !text.contains("app-secret") && !text.contains("app-id"),
            "{text}"
        );
        assert!(listed["servers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["ownApp"] == true));
        let shared = mcp_clients::get(home.path(), "drive").unwrap();
        assert_eq!(shared.client_secret.as_deref(), Some("app-secret"));
        assert_eq!(shared.scope.as_deref(), Some("drive"));
        assert!(shared.is_for("https://drivemcp.googleapis.com/mcp/v1"));
        handle(&e, MCP_REMOVE, &json!({"name": "gmail"}))
            .unwrap()
            .unwrap();
        assert!(mcp_clients::get(home.path(), "gmail").is_none());
        assert!(!mcp_auth::signed_in(home.path()).contains(&"gmail".to_string()));
        assert!(mcp_clients::get(home.path(), "drive").is_some());
    }

    #[test]
    fn an_own_oauth_app_is_refused_for_a_program_or_when_written_wrong() {
        let home = tempfile::tempdir().unwrap();
        let e = engine(home.path());
        let program = json!({"name": "x", "command": ["npx"], "oauthClient": {"clientId": "a"}});
        assert!(handle(&e, MCP_ADD, &program).unwrap().is_err());
        let missing =
            json!({"name": "x", "url": "https://e/mcp", "oauthClient": {"sameAs": "nope"}});
        assert!(handle(&e, MCP_ADD, &missing).unwrap().is_err());
        let empty = json!({"name": "x", "url": "https://e/mcp", "oauthClient": {"clientId": " "}});
        assert!(handle(&e, MCP_ADD, &empty).unwrap().is_err());
        // A refused app leaves no server behind.
        assert!(!mcp_file::path(home.path()).exists());
    }

    #[test]
    fn the_agents_include_the_built_in_ones() {
        let home = tempfile::tempdir().unwrap();
        let e = engine(home.path());
        let listed = handle(&e, AGENTS, &json!({ "cwd": home.path() }))
            .unwrap()
            .unwrap();
        let agents = listed["agents"].as_array().unwrap();
        assert!(!agents.is_empty());
        assert!(agents.iter().any(|a| a["path"].is_null()));
    }
}
