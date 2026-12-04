//! Connecting providers from a client: listing the ones codezal can reach, taking a key typed into the client,
//! and listing models. Codezal's own methods, beside ACP's `providers/*`, which carry a whole configuration.
//!
//! A key travels only in the `_codezal/providers/login` request and is checked before it is kept: a provider that
//! refuses it leaves nothing behind. Answers never hold a key.

use std::sync::Arc;

use codezal_protocol::RpcError;
use codezal_providers::models::{list_models, ListError, ModelInfo};
use serde_json::{json, Value};

use crate::{auth, qualify, Engine};

pub const PROVIDERS: &str = "_codezal/providers";
pub const LOGIN: &str = "_codezal/providers/login";
pub const LOGOUT: &str = "_codezal/providers/logout";
pub const MODELS: &str = "_codezal/models";

/// Answers one of the methods above; `None` for any other method.
pub async fn handle(
    engine: &Arc<Engine>,
    method: &str,
    params: &Value,
) -> Option<Result<Value, RpcError>> {
    Some(match method {
        PROVIDERS => Ok(providers(engine)),
        LOGIN => login(engine, params).await,
        LOGOUT => logout(engine, params),
        MODELS => Ok(models(engine, params).await),
        _ => return None,
    })
}

/// Read by hand rather than through serde: a parse error could quote the value, and this one may be a key.
fn string_param<'a>(params: &'a Value, name: &str) -> Result<&'a str, RpcError> {
    params
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params(format!("{name} is required")))
}

/// Every provider, with where its key comes from (`key`: client, saved, env, none, or null when it has none).
fn providers(engine: &Engine) -> Value {
    let active = engine.active_provider();
    let list: Vec<Value> = engine
        .config
        .providers
        .iter()
        .map(|e| {
            json!({
                "providerId": e.id,
                "name": e.name,
                "apiType": e.api.as_acp(),
                "baseUrl": e.base_url,
                "envVar": e.api_key_env,
                "configured": e.configured,
                "key": engine.key_source(&e.id),
                "active": active.as_deref() == Some(e.id.as_str()),
            })
        })
        .collect();
    json!({ "providers": list, "authFile": auth::path(engine.home()) })
}

async fn login(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let id = string_param(params, "providerId")?;
    let key = string_param(params, "apiKey")?;
    let entry = engine
        .config
        .providers
        .iter()
        .find(|e| e.id == id)
        .ok_or_else(|| RpcError::invalid_params(format!("unknown provider `{id}`")))?;
    let cfg = entry.with_key(key);
    let (listed, warning) = match list_models(&engine.http, &cfg).await {
        Ok(models) => (Some(models), None),
        Err(ListError::Rejected) => {
            return Err(RpcError::auth_required(
                "key_rejected",
                "the provider refused this key; check it and try again",
            ))
        }
        // The key may be good: some providers list no models. It is kept, and the person told it is unchecked.
        Err(e) => (None, Some(format!("{e}; the key is kept unchecked"))),
    };
    let saved = auth::save(engine.home(), id, key);
    engine.log_in(cfg, listed);
    let warning = match saved {
        Ok(()) => warning,
        Err(e) => {
            tracing::warn!("cannot save the key of `{id}`: {e}");
            Some(format!(
                "the key works but could not be saved ({}); it lasts until codezal quits",
                e.kind()
            ))
        }
    };
    Ok(json!({
        "providerId": id,
        "verified": warning.is_none(),
        "warning": warning,
        "models": model_rows(engine, id, &engine.listed(id).unwrap_or_default()),
    }))
}

fn logout(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let id = string_param(params, "providerId")?;
    let removed = auth::remove(engine.home(), id)
        .map_err(|e| RpcError::internal(format!("cannot change auth.json: {e}")))?;
    engine.log_out(id);
    Ok(json!({ "removed": removed, "key": engine.key_source(id) }))
}

/// The models of every provider that can be called, or of `providerId` alone. Providers whose models the config
/// file does not list are asked, all at once; what they answer is kept for the rest of the run.
async fn models(engine: &Engine, params: &Value) -> Value {
    let only = params.get("providerId").and_then(Value::as_str);
    let refresh = params
        .get("refresh")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let ids: Vec<String> = engine
        .config
        .providers
        .iter()
        .map(|e| e.id.clone())
        .filter(|id| only.is_none_or(|o| o == id) && engine.connected(id))
        .collect();
    let lookups = ids.iter().map(|id| async move {
        let configured = !engine.configured_models(id).is_empty();
        let cached = engine.listed(id).filter(|_| !refresh);
        if configured || cached.is_some() {
            return (id, Ok(cached.unwrap_or_default()));
        }
        let Some(cfg) = engine.ready(id) else {
            return (id, Ok(Vec::new()));
        };
        let got = list_models(&engine.http, &cfg).await;
        if let Ok(m) = &got {
            engine.set_listed(id, m.clone());
        }
        (id, got)
    });
    let active = engine.active_provider();
    let mut out: Vec<Value> = futures::future::join_all(lookups)
        .await
        .into_iter()
        .map(|(id, got)| {
            let name = engine
                .config
                .providers
                .iter()
                .find(|e| &e.id == id)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| id.clone());
            let (listed, error) = match got {
                Ok(m) => (m, None),
                Err(e) => (Vec::new(), Some(e.to_string())),
            };
            json!({
                "providerId": id,
                "name": name,
                "active": active.as_deref() == Some(id.as_str()),
                "models": model_rows(engine, id, &listed),
                "error": error,
            })
        })
        .collect();
    // The provider in use first, the others as the config and the catalog order them.
    out.sort_by_key(|v| !v["active"].as_bool().unwrap_or(false));
    json!({ "providers": out, "current": engine.default_model() })
}

/// A provider's models as `{value, id, name}`: the config file's when it lists some, else `listed`.
fn model_rows(engine: &Engine, id: &str, listed: &[ModelInfo]) -> Vec<Value> {
    let configured = engine.configured_models(id);
    let rows: Vec<(String, Option<String>)> = if configured.is_empty() {
        listed
            .iter()
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect()
    } else {
        configured.into_iter().map(|m| (m, None)).collect()
    };
    rows.into_iter()
        .map(|(m, name)| json!({"value": qualify(id, &m), "id": m, "name": name}))
        .collect()
}
