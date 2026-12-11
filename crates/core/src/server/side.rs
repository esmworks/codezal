//! Side chats: a read-only copy of a session's conversation so far, to ask about it without touching it or waiting
//! for its turn. `_codezal/session/side` starts one; it is opened with `session/load` like any session, runs in plan
//! mode (nothing changed, a command that only reads runs, any other is asked about) and is left out of the list.
//! A session keeps one side chat: starting another deletes the one before, and deleting the session deletes it.
//! `_codezal/session/promote` makes a side chat a session of its own: listed, in the mode new sessions start in.

use std::sync::Arc;

use codezal_protocol::{RpcError, SessionIdParams, SessionNotification, SessionUpdate};
use codezal_providers::Item;
use codezal_store::Record;
use serde_json::{json, Value};

use super::{close_mcp, parse, session};
use crate::{Client, Engine};

/// `_codezal/session/side`: `{sessionId}` gives `{sessionId}`, the side chat started from the session as it is now.
pub(super) async fn start(engine: &Arc<Engine>, params: Value) -> Result<Value, RpcError> {
    let p: SessionIdParams = parse(params)?;
    let s = session(engine, &p.session_id)?;
    if s.parent.is_some() {
        return Err(RpcError::invalid_request(
            "a subagent's session has no side chat",
        ));
    }
    let (items, title) = {
        let st = s.state.lock().await;
        (st.items.clone(), st.title.clone())
    };
    let items = settled(items);
    if items.is_empty() {
        return Err(RpcError::invalid_request(
            "this session has no conversation to ask about yet",
        ));
    }
    for old in engine.store.sides_of(&s.id) {
        drop_open(engine, &old).await;
        let _ = engine.store.delete(&old);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let title = format!("{} (side)", title.as_deref().unwrap_or("Chat"));
    engine
        .store
        .side(&s.id, &id, &items, &title)
        .map_err(|e| RpcError::internal(format!("cannot write the side chat: {e:#}")))?;
    Ok(json!({ "sessionId": id }))
}

/// `_codezal/session/promote`: `{sessionId}` makes the side chat a session of its own.
pub(super) async fn promote(
    engine: &Arc<Engine>,
    client: &Arc<dyn Client>,
    params: Value,
) -> Result<Value, RpcError> {
    let p: SessionIdParams = parse(params)?;
    let data = engine
        .store
        .load(&p.session_id)
        .map_err(|e| RpcError::invalid_params(format!("{e:#}")))?
        .ok_or_else(|| RpcError::resource_not_found(format!("no session {}", p.session_id)))?;
    if data.side_of.is_none() {
        return Err(RpcError::invalid_request("this session is not a side chat"));
    }
    engine
        .store
        .append(&p.session_id, &[Record::Side { of: None }])
        .map_err(|e| RpcError::internal(format!("{e:#}")))?;
    if let Some(s) = engine.session(&p.session_id) {
        let mode = engine.config.default_mode.clone();
        s.state.lock().await.mode = mode.clone();
        client.notify(SessionNotification {
            session_id: s.id.clone(),
            update: SessionUpdate::CurrentModeUpdate {
                current_mode_id: mode,
            },
        });
    }
    Ok(json!({}))
}

/// Closes the side chats of session `id` that are open, before it is deleted with them.
pub(super) async fn close_sides(engine: &Engine, id: &str) {
    for side in engine.store.sides_of(id) {
        drop_open(engine, &side).await;
    }
}

async fn drop_open(engine: &Engine, id: &str) {
    if let Some(s) = engine.remove_session(id) {
        s.cancel();
        s.wake.close();
        s.stop_keeping_warm();
        close_mcp(&s).await;
    }
}

/// A conversation copied while its turn may be running, made one a model can go on from: no snapshots, which
/// belong to the session the files were recorded for; a call still running answered as cut short; a block of
/// reasoning at the end, which needs the answer it led to, left out.
fn settled(items: Vec<Item>) -> Vec<Item> {
    let mut items: Vec<Item> = items
        .into_iter()
        .map(|item| match item {
            Item::User { content, .. } => Item::User {
                content,
                checkpoint: None,
            },
            other => other,
        })
        .collect();
    while matches!(items.last(), Some(Item::Reasoning { .. })) {
        items.pop();
    }
    codezal_providers::history::close_dangling_calls(&mut items);
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_taken_mid_turn_ends_where_a_model_can_go_on() {
        let items = vec![
            Item::User {
                content: vec![codezal_providers::Part::Text { text: "x".into() }],
                checkpoint: Some("snap".into()),
            },
            Item::ToolCall {
                call_id: "c1".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            },
        ];
        let out = settled(items);
        assert!(matches!(
            &out[0],
            Item::User {
                checkpoint: None,
                ..
            }
        ));
        assert!(
            matches!(out.last(), Some(Item::ToolResult { call_id, .. }) if call_id == "c1"),
            "{out:?}"
        );
    }
}
