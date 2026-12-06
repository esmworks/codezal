//! The list of stored sessions and their archive marks, as a client asks for them.

use std::path::PathBuf;

use codezal_protocol::{ArchiveParams, RpcError, SessionInfo};
use serde_json::{json, Value};

use super::parse;
use crate::Engine;

/// `session/list`: the stored sessions, of the folder `cwd` when given, newest first. Whether a session is a branch
/// or archived goes in `_meta.codezal`.
pub(super) fn list(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
    let list = engine
        .store
        .list(cwd.as_deref())
        .map_err(|e| RpcError::internal(format!("{e:#}")))?;
    let sessions: Vec<SessionInfo> = list
        .into_iter()
        .map(|s| {
            let mut codezal = serde_json::Map::new();
            if let Some(from) = s.branch_of {
                codezal.insert("branchOf".into(), json!(from));
            }
            if s.archived {
                codezal.insert("archived".into(), json!(true));
            }
            SessionInfo {
                session_id: s.id,
                cwd: s.cwd.display().to_string(),
                title: s.title,
                updated_at: Some(chrono::DateTime::<chrono::Utc>::from(s.updated_at).to_rfc3339()),
                meta: (!codezal.is_empty()).then(|| json!({ "codezal": codezal })),
            }
        })
        .collect();
    Ok(json!({ "sessions": sessions }))
}

/// `_codezal/session/archive`: puts a session in the archive or takes it back out.
pub(super) fn archive(engine: &Engine, params: Value) -> Result<Value, RpcError> {
    let p: ArchiveParams = parse(params)?;
    engine
        .store
        .set_archived(&p.session_id, p.archived)
        .map_err(|e| RpcError::invalid_params(format!("{e:#}")))?;
    Ok(json!({}))
}
