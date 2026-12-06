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

use codezal_protocol::method::{
    MODELS, PROVIDERS_LOGIN as LOGIN, PROVIDERS_LOGOUT as LOGOUT, PROVIDERS_REACHABLE as PROVIDERS,
    QUOTA,
};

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
        QUOTA => crate::quota::quota(engine, params).await,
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
    // Keys are printable ASCII; anything else (a typographic dash, a stray control character) would only fail
    // every later request.
    if !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(RpcError::invalid_params(
            "the key holds spaces or characters keys never have; check it and try again",
        ));
    }
    let cfg = entry.with_key(key);
    let (listed, warning) = match list_models(&engine.http, &cfg).await {
        Ok(models) => (Some(models), None),
        Err(ListError::Rejected) => {
            return Err(RpcError::auth_required(
                "key_rejected",
                "the provider refused this key; check it and try again",
            ))
        }
        // Nothing is known about the key, so it is not kept: a typo would otherwise be saved while offline.
        Err(e @ (ListError::Unreachable(_) | ListError::Unusable)) => {
            return Err(RpcError::invalid_params(format!(
                "{e}; nothing was saved, try again"
            )))
        }
        // The provider answered but lists no models; the key may be good. It is kept, and the person told it is
        // unchecked.
        Err(e @ ListError::Unavailable(_)) => (None, Some(format!("saved without a check: {e}"))),
    };
    let saved = auth::save(engine.home(), id, key);
    engine.log_in(cfg, listed);
    let warning = match saved {
        Ok(()) => warning,
        Err(e) => {
            tracing::warn!("cannot save the key of `{id}`: {e}");
            Some(format!(
                "the key works but could not be saved ({e}); it lasts until codezal quits"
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
        // The provider in use is offered even when its variable is unset; asking it without a key would only be
        // refused, and blame a key nobody gave.
        if engine.key_source(id) == Some("none") {
            if let Some(var) = engine
                .config
                .providers
                .iter()
                .find(|e| &e.id == id)
                .and_then(|e| e.api_key_env.as_deref())
            {
                return (
                    id,
                    Err(format!(
                        "no key yet: set ${var}, or enter one with Ctrl+K in the provider list"
                    )),
                );
            }
        }
        let got = list_models(&engine.http, &cfg)
            .await
            .map_err(|e| e.to_string());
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
                Err(e) => (Vec::new(), Some(e)),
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

/// A provider's models as `{value, id, name, contextWindow}`: the config file's when it lists some, else `listed`.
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
        .map(|(m, name)| {
            let window = engine.known_window(id, &m);
            json!({"value": qualify(id, &m), "id": m, "name": name, "contextWindow": window})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FileConfig, Stored};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A provider on localhost answering every request with `status` and `body`.
    async fn provider(status: &'static str, body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        format!("http://{addr}/v1")
    }

    fn engine(home: &std::path::Path, base: &str) -> Arc<Engine> {
        let json = format!(
            r#"{{"providers":{{"p":{{"apiType":"openai","baseUrl":"{base}","apiKeyEnv":"CZ_TEST_UNSET"}}}}}}"#
        );
        let file: FileConfig = serde_json::from_str(&json).unwrap();
        let config =
            crate::Config::from_parts_with(home, file, &|_| None, &Stored::default()).unwrap();
        Engine::new(config, None).unwrap()
    }

    #[tokio::test]
    async fn a_refused_key_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path(), &provider("401 Unauthorized", "{}").await);
        let r = handle(&e, LOGIN, &json!({"providerId": "p", "apiKey": "bad"}))
            .await
            .unwrap();
        assert!(r.is_err());
        assert!(!auth::path(dir.path()).exists());
        assert_eq!(e.key_source("p"), Some("none"));
    }

    #[tokio::test]
    async fn a_good_key_is_saved_with_the_models_it_lists() {
        let dir = tempfile::tempdir().unwrap();
        let base = provider("200 OK", r#"{"data":[{"id":"m2"},{"id":"m1"}]}"#).await;
        let e = engine(dir.path(), &base);
        let r = handle(&e, LOGIN, &json!({"providerId": "p", "apiKey": " good "}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r["verified"], true);
        assert_eq!(r["models"][0]["value"], "p::m1");
        assert_eq!(auth::load(dir.path())["p"], "good");
        assert_eq!(e.key_source("p"), Some("saved"));
        let listed = handle(&e, MODELS, &json!({})).await.unwrap().unwrap();
        assert_eq!(listed["providers"][0]["models"][1]["id"], "m2");
        // Nothing the client gets back holds the key.
        assert!(!r.to_string().contains("good\""));
        let all = handle(&e, PROVIDERS, &json!({})).await.unwrap().unwrap();
        assert!(!all.to_string().contains("good\""));
    }

    #[tokio::test]
    async fn a_provider_without_a_model_list_keeps_the_key_unchecked() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path(), &provider("404 Not Found", "").await);
        let r = handle(&e, LOGIN, &json!({"providerId": "p", "apiKey": "k"}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r["verified"], false);
        assert!(r["warning"].as_str().unwrap().contains("HTTP 404"));
        assert_eq!(auth::load(dir.path())["p"], "k");
    }

    #[tokio::test]
    async fn keys_that_cannot_work_or_be_checked_are_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path(), &provider("200 OK", r#"{"data":[]}"#).await);
        for key in ["sk-abc\u{2026}", "sk\u{7}x", "two words"] {
            let r = handle(&e, LOGIN, &json!({"providerId": "p", "apiKey": key}))
                .await
                .unwrap();
            assert!(r.is_err(), "{key:?}");
        }
        // A port nothing listens on.
        let closed = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let e = engine(dir.path(), &format!("http://{closed}/v1"));
        let r = handle(&e, LOGIN, &json!({"providerId": "p", "apiKey": "k"}))
            .await
            .unwrap();
        assert!(r.unwrap_err().data.unwrap()["details"]
            .as_str()
            .unwrap()
            .contains("nothing was saved"));
        assert!(!auth::path(dir.path()).exists());
    }

    #[tokio::test]
    async fn the_provider_in_use_without_its_key_is_not_asked() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path(), &provider("401 Unauthorized", "{}").await);
        let r = handle(&e, MODELS, &json!({})).await.unwrap().unwrap();
        let error = r["providers"][0]["error"].as_str().unwrap();
        assert!(error.contains("$CZ_TEST_UNSET"), "{error}");
    }
}
