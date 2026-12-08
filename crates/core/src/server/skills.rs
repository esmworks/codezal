//! The skills for a client to show and turn on or off: `_codezal/skills/list` and `_codezal/skills/set`.

use std::path::PathBuf;
use std::sync::Arc;

use codezal_protocol::RpcError;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{announce_commands, parse, Peer};
use crate::Engine;

#[derive(Deserialize)]
struct ListParams {
    cwd: PathBuf,
}

#[derive(Deserialize)]
struct SetParams {
    name: String,
    enabled: bool,
}

/// `_codezal/skills/list`: `{cwd}` gives `{dir, skills}`, each skill `{name, description, path, scope, enabled,
/// commandOnly}`; `dir` is Codezal's own skill folder.
pub(super) fn list(engine: &Engine, params: Value) -> Result<Value, RpcError> {
    let p: ListParams = parse(params)?;
    if !p.cwd.is_absolute() {
        return Err(RpcError::invalid_params("cwd must be an absolute path"));
    }
    let off = crate::skills::off(engine.home());
    let skills: Vec<Value> = crate::prompt::all_skills(&p.cwd, engine.home())
        .into_iter()
        .map(|s| {
            json!({
                "name": s.name,
                "description": s.description,
                "path": s.path,
                "scope": crate::skills::scope(&s.path, &p.cwd, engine.home()),
                "enabled": !off.contains(&s.name),
                "commandOnly": s.hidden,
            })
        })
        .collect();
    Ok(json!({ "dir": engine.home().join("skills"), "skills": skills }))
}

/// `_codezal/skills/set`: `{name, enabled}` turns a skill on or off; the open sessions announce their commands
/// again, so `/skill:` suggestions follow.
pub(super) fn set(engine: &Engine, peer: &Arc<Peer>, params: Value) -> Result<Value, RpcError> {
    let p: SetParams = parse(params)?;
    if p.name.trim().is_empty() {
        return Err(RpcError::invalid_params("a skill's name is needed"));
    }
    crate::skills::set(engine.home(), &p.name, p.enabled)
        .map_err(|e| RpcError::internal(format!("cannot keep it: {e:#}")))?;
    for s in engine.all_sessions() {
        announce_commands(engine, peer, &s);
    }
    Ok(json!({}))
}
