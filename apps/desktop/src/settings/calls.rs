//! What the settings screen asks of the agent, and its answers. They ride the window's one ACP connection; this
//! is the part that runs on the agent's side of it.

use codezal_client::AcpClient;
use codezal_protocol::method;
use serde_json::{Value, json};

#[derive(Debug)]
pub enum Call {
    /// The providers codezal knows, each with where its key comes from.
    Providers,
    /// Checks a key with its provider and keeps it; the key goes nowhere else. A `spare` joins the keys kept,
    /// to be tried when the ones before it reach their limit; otherwise it takes the first key's place.
    Login {
        provider: String,
        key: String,
        spare: bool,
    },
    /// Forgets the keys kept for a provider, spares too, or with `spare` only that one, by its place among them.
    Logout {
        provider: String,
        spare: Option<usize>,
    },
    /// Adds a provider at an address of the person's, once it answers with its models.
    Add {
        params: Value,
    },
    /// Removes a provider added here, with its key.
    Remove {
        provider: String,
        name: String,
    },
    /// The model and thinking level new chats get, and the choices for each, read from a session made for the
    /// purpose and closed again. With `set`, that option is changed first, which codezal keeps for new chats.
    Defaults {
        cwd: String,
        set: Option<(String, String)>,
    },
    /// The MCP servers a chat in `cwd` could use.
    McpList {
        cwd: String,
    },
    McpAdd {
        params: Value,
    },
    McpRemove {
        name: String,
    },
    McpLogout {
        name: String,
    },
    /// The subagents of `cwd`.
    Agents {
        cwd: String,
    },
    /// The memory's notes for `cwd`.
    MemoryList {
        cwd: String,
    },
    MemorySave {
        params: Value,
    },
    MemoryRemove {
        params: Value,
    },
    /// The skills found for `cwd`.
    SkillsList {
        cwd: String,
    },
    SkillsSet {
        name: String,
        enabled: bool,
    },
    /// The usage ledger summed over the last `days` days.
    Usage {
        days: u32,
    },
    /// The settings picked for codezal, each with whether its config file fixes it.
    Settings,
    /// Picks one of them; a null value forgets the pick.
    SettingsSet {
        key: String,
        value: Value,
    },
}

#[derive(Debug)]
pub enum Answer {
    Providers(Result<Value, String>),
    LoggedIn {
        provider: String,
        result: Result<Value, String>,
    },
    LoggedOut(Result<Value, String>),
    Added(Result<Value, String>),
    Removed {
        name: String,
        result: Result<Value, String>,
    },
    Defaults(Result<Value, String>),
    McpListed(Result<Value, String>),
    /// A server was added (`added`), removed or signed out of.
    McpChanged {
        added: bool,
        result: Result<Value, String>,
    },
    AgentsListed(Result<Value, String>),
    MemoryListed(Result<Value, String>),
    /// A note was saved or deleted.
    MemoryChanged(Result<Value, String>),
    SkillsListed(Result<Value, String>),
    /// A skill was turned on or off.
    SkillsChanged(Result<Value, String>),
    Usage(Result<Value, String>),
    /// The settings picked for codezal as they stand after a read or a pick.
    Settings(Result<Value, String>),
}

/// An error reads as what codezal said of it; its code's name says little to the person.
fn result(r: Result<Value, codezal_protocol::RpcError>) -> Result<Value, String> {
    r.map_err(|e| {
        e.data
            .as_ref()
            .and_then(|d| d["details"].as_str())
            .map_or(e.message, str::to_owned)
    })
}

pub async fn answer(client: &AcpClient, call: Call) -> Answer {
    match call {
        Call::Providers => Answer::Providers(result(
            client.request(method::PROVIDERS_REACHABLE, json!({})).await,
        )),
        Call::Login {
            provider,
            key,
            spare,
        } => {
            let r = client
                .request(
                    method::PROVIDERS_LOGIN,
                    json!({ "providerId": provider, "apiKey": key, "spare": spare }),
                )
                .await;
            Answer::LoggedIn {
                provider,
                result: result(r),
            }
        }
        Call::Logout { provider, spare } => {
            let params = match spare {
                Some(index) => json!({ "providerId": provider, "spare": index }),
                None => json!({ "providerId": provider }),
            };
            Answer::LoggedOut(result(
                client.request(method::PROVIDERS_LOGOUT, params).await,
            ))
        }
        Call::Add { params } => {
            Answer::Added(result(client.request(method::PROVIDERS_ADD, params).await))
        }
        Call::Remove { provider, name } => {
            let r = client
                .request(method::PROVIDERS_REMOVE, json!({ "providerId": provider }))
                .await;
            Answer::Removed {
                name,
                result: result(r),
            }
        }
        Call::Defaults { cwd, set } => Answer::Defaults(defaults(client, cwd, set).await),
        Call::McpList { cwd } => Answer::McpListed(result(
            client
                .request(method::MCP_LIST, json!({ "cwd": cwd }))
                .await,
        )),
        Call::McpAdd { params } => Answer::McpChanged {
            added: true,
            result: result(client.request(method::MCP_ADD, params).await),
        },
        Call::McpRemove { name } => Answer::McpChanged {
            added: false,
            result: result(
                client
                    .request(method::MCP_REMOVE, json!({ "name": name }))
                    .await,
            ),
        },
        Call::McpLogout { name } => Answer::McpChanged {
            added: false,
            result: result(
                client
                    .request(method::MCP_LOGOUT, json!({ "name": name }))
                    .await,
            ),
        },
        Call::Agents { cwd } => Answer::AgentsListed(result(
            client.request(method::AGENTS, json!({ "cwd": cwd })).await,
        )),
        Call::MemoryList { cwd } => Answer::MemoryListed(result(
            client
                .request(method::MEMORY_LIST, json!({ "cwd": cwd }))
                .await,
        )),
        Call::MemorySave { params } => {
            Answer::MemoryChanged(result(client.request(method::MEMORY_SAVE, params).await))
        }
        Call::SkillsList { cwd } => Answer::SkillsListed(result(
            client
                .request(method::SKILLS_LIST, json!({ "cwd": cwd }))
                .await,
        )),
        Call::SkillsSet { name, enabled } => Answer::SkillsChanged(result(
            client
                .request(
                    method::SKILLS_SET,
                    json!({ "name": name, "enabled": enabled }),
                )
                .await,
        )),
        Call::Usage { days } => Answer::Usage(result(
            client.request(method::USAGE, json!({ "days": days })).await,
        )),
        Call::MemoryRemove { params } => {
            Answer::MemoryChanged(result(client.request(method::MEMORY_REMOVE, params).await))
        }
        Call::Settings => {
            Answer::Settings(result(client.request(method::SETTINGS, json!({})).await))
        }
        Call::SettingsSet { key, value } => Answer::Settings(result(
            client
                .request(method::SETTINGS_SET, json!({ "key": key, "value": value }))
                .await,
        )),
    }
}

/// A session nobody writes to leaves no file behind, so opening one to read or change the defaults costs nothing
/// but the round trips.
async fn defaults(
    client: &AcpClient,
    cwd: String,
    set: Option<(String, String)>,
) -> Result<Value, String> {
    let made = result(
        client
            .request(method::SESSION_NEW, json!({ "cwd": cwd, "mcpServers": [] }))
            .await,
    )?;
    let Some(id) = made
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return Err("session/new gave no session id".into());
    };
    let options = match set {
        None => Ok(made.get("configOptions").cloned().unwrap_or(Value::Null)),
        Some((config, value)) => result(
            client
                .request(
                    method::SESSION_SET_CONFIG_OPTION,
                    json!({ "sessionId": id, "configId": config, "value": value }),
                )
                .await,
        )
        .map(|v| v.get("configOptions").cloned().unwrap_or(Value::Null)),
    };
    let _ = client
        .request(method::SESSION_CLOSE, json!({ "sessionId": id }))
        .await;
    options
}
