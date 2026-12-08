//! The memory's notes for a client to show and change: `_codezal/memory/list`, `save` and `remove`. Each takes the
//! working folder the notes are for, never a path: the folders are worked out here ([`crate::memory`]).

use std::path::PathBuf;

use codezal_protocol::RpcError;
use serde::Deserialize;
use serde_json::{json, Value};

use super::parse;
use crate::memory::{self, Scope};
use crate::Engine;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListParams {
    cwd: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveParams {
    cwd: PathBuf,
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
#[serde(rename_all = "camelCase")]
struct RemoveParams {
    cwd: PathBuf,
    scope: Scope,
    file: String,
}

fn absolute(cwd: &std::path::Path) -> Result<(), RpcError> {
    if cwd.is_absolute() {
        Ok(())
    } else {
        Err(RpcError::invalid_params("cwd must be an absolute path"))
    }
}

/// `_codezal/memory/list`: `{cwd}` gives `{enabled, global, project}`, each `{dir, notes}`.
pub(super) fn list(engine: &Engine, params: Value) -> Result<Value, RpcError> {
    let p: ListParams = parse(params)?;
    absolute(&p.cwd)?;
    let folder = |scope| {
        let dir = memory::dir(engine.home(), &p.cwd, scope);
        json!({ "dir": dir, "notes": memory::notes(&dir) })
    };
    Ok(json!({
        "enabled": engine.config.memory,
        "global": folder(Scope::Global),
        "project": folder(Scope::Project),
    }))
}

/// `_codezal/memory/save`: `{cwd, scope, file?, name, description, type, body}` gives `{note}`; with `file` it
/// changes that note, without it adds one.
pub(super) fn save(engine: &Engine, params: Value) -> Result<Value, RpcError> {
    let p: SaveParams = parse(params)?;
    absolute(&p.cwd)?;
    let dir = memory::dir(engine.home(), &p.cwd, p.scope);
    let note = memory::save(
        &dir,
        p.file.as_deref(),
        &p.name,
        &p.description,
        &p.kind,
        &p.body,
    )
    .map_err(|e| RpcError::invalid_params(format!("{e:#}")))?;
    Ok(json!({ "note": note }))
}

/// `_codezal/memory/remove`: `{cwd, scope, file}` deletes the note and its line in the index.
pub(super) fn remove(engine: &Engine, params: Value) -> Result<Value, RpcError> {
    let p: RemoveParams = parse(params)?;
    absolute(&p.cwd)?;
    let dir = memory::dir(engine.home(), &p.cwd, p.scope);
    memory::remove(&dir, &p.file).map_err(|e| RpcError::invalid_params(format!("{e:#}")))?;
    Ok(json!({}))
}
