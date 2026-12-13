//! Connecting providers from a client: listing the ones codezal can reach, taking a key typed into the client,
//! and listing models. Codezal's own methods, beside ACP's `providers/*`, which carry a whole configuration.
//!
//! A key travels only in the `_codezal/providers/login` request and is checked before it is kept: a provider that
//! refuses it leaves nothing behind. Answers never hold a key, only its last characters to tell keys apart. A
//! provider may have several keys (`spare` in login and logout): the first is used until it reaches its limit.

use std::sync::Arc;

use codezal_protocol::RpcError;
use codezal_providers::models::{list_models, ListError, ModelInfo};
use serde_json::{json, Value};

use crate::{auth, qualify, Engine};

use codezal_protocol::method::{
    MODELS, PROVIDERS_ADD as ADD, PROVIDERS_LOGIN as LOGIN, PROVIDERS_LOGOUT as LOGOUT,
    PROVIDERS_REACHABLE as PROVIDERS, PROVIDERS_REMOVE as REMOVE, QUOTA,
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
        ADD => add(engine, params).await,
        REMOVE => remove(engine, params),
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
        .provider_entries()
        .iter()
        .map(|e| {
            json!({
                "providerId": e.id,
                "name": e.name,
                "apiType": e.api.as_acp(),
                "baseUrl": e.base_url,
                "envVar": e.api_key_env,
                "spareKeys": engine
                    .ready(&e.id)
                    .map(|c| c.key_hints().into_iter().skip(1).collect::<Vec<_>>())
                    .unwrap_or_default(),
                "configured": e.configured,
                "added": e.added,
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
        .provider_entry(id)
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
    // A spare joins the keys already saved; a first key replaces the first one and keeps the spares.
    let spare = params.get("spare").and_then(Value::as_bool) == Some(true);
    let saved = if spare {
        auth::add_spare(engine.home(), id, key).map(|_| ())
    } else {
        auth::save(engine.home(), id, key)
    };
    if let (true, Err(e)) = (spare, &saved) {
        return Err(RpcError::internal(format!(
            "the key works but could not be saved ({e}); nothing changed"
        )));
    }
    let cfg = match &saved {
        Ok(()) => auth::load_keys(engine.home())
            .get(id)
            .map_or(cfg, |keys| entry.with_keys(keys)),
        Err(_) => cfg,
    };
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

/// Adds a provider at the address the person gives (`name`, `apiType`, `baseUrl`, and `apiKey` when it needs one).
/// It is asked for its models first: one that cannot be reached, or refuses the key, leaves nothing behind.
async fn add(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let name = string_param(params, "name")?;
    let api_type = string_param(params, "apiType")?;
    let base_url = string_param(params, "baseUrl")?.trim_end_matches('/');
    let key = params
        .get("apiKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty());
    let api = match api_type {
        "openai" | "anthropic" => codezal_providers::ApiType::from_acp(api_type)
            .ok_or_else(|| RpcError::invalid_params("unknown apiType"))?,
        _ => return Err(RpcError::invalid_params("apiType is openai or anthropic")),
    };
    if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
        return Err(RpcError::invalid_params(
            "the address starts with https:// or http://",
        ));
    }
    if key.is_some_and(|k| !k.bytes().all(|b| b.is_ascii_graphic())) {
        return Err(RpcError::invalid_params(
            "the key holds spaces or characters keys never have; check it and try again",
        ));
    }
    let taken: Vec<String> = engine
        .provider_entries()
        .into_iter()
        .map(|e| e.id)
        .collect();
    let id = crate::added_providers::new_id(name, &taken);
    let entry = crate::added_providers::entry(&id, name, api, base_url, key);
    let cfg = entry
        .ready()
        .cloned()
        .ok_or_else(|| RpcError::internal("the provider cannot be called"))?;
    let (listed, warning) = match list_models(&engine.http, &cfg).await {
        Ok(models) => (models, None),
        Err(ListError::Rejected) => {
            return Err(RpcError::auth_required(
                "key_rejected",
                match key {
                    Some(_) => "the provider refused this key; check it and try again",
                    None => "the provider asks for a key; enter one",
                },
            ))
        }
        Err(e @ (ListError::Unreachable(_) | ListError::Unusable)) => {
            return Err(RpcError::invalid_params(format!(
                "{e}; nothing was added, check the address and try again"
            )))
        }
        Err(e @ ListError::Unavailable(_)) => {
            (Vec::new(), Some(format!("added without a model list: {e}")))
        }
    };
    crate::added_providers::add(engine.home(), &id, name, api_type, base_url)
        .map_err(|e| RpcError::internal(format!("cannot keep the provider: {e:#}")))?;
    let mut warning = warning;
    // A key saved under this id before, for a provider removed by hand since, must not go to this address.
    if key.is_none() {
        if let Err(e) = auth::remove(engine.home(), &id) {
            tracing::warn!("cannot remove an old key of `{id}`: {e}");
        }
    }
    if let Some(k) = key {
        if let Err(e) = auth::save(engine.home(), &id, k) {
            tracing::warn!("cannot save the key of `{id}`: {e}");
            warning = Some(format!(
                "the key works but could not be saved ({e}); it lasts until codezal quits"
            ));
        }
    }
    engine.add_provider(entry);
    if !listed.is_empty() {
        engine.set_listed(&id, listed);
    }
    Ok(json!({
        "providerId": id,
        "name": name,
        "warning": warning,
        "models": model_rows(engine, &id, &engine.listed(&id).unwrap_or_default()),
    }))
}

fn logout(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let id = string_param(params, "providerId")?;
    // One spare, by its place in `spareKeys`; the first key and the others stay.
    if let Some(index) = params.get("spare").and_then(Value::as_u64) {
        let removed = auth::remove_spare(
            engine.home(),
            id,
            usize::try_from(index).unwrap_or(usize::MAX),
        )
        .map_err(|e| RpcError::internal(format!("cannot change auth.json: {e}")))?;
        if removed {
            let keys = auth::load_keys(engine.home());
            if let (Some(entry), Some(keys)) = (engine.provider_entry(id), keys.get(id)) {
                engine.log_in(entry.with_keys(keys), None);
            }
        }
        return Ok(json!({ "removed": removed, "key": engine.key_source(id) }));
    }
    let removed = auth::remove(engine.home(), id)
        .map_err(|e| RpcError::internal(format!("cannot change auth.json: {e}")))?;
    engine.log_out(id);
    Ok(json!({ "removed": removed, "key": engine.key_source(id) }))
}

/// Removes provider `providerId`, added from a client, with its saved key; one of the config file is the person's
/// own writing and stays.
fn remove(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let id = string_param(params, "providerId")?;
    let entry = engine
        .provider_entry(id)
        .ok_or_else(|| RpcError::invalid_params(format!("unknown provider `{id}`")))?;
    if !entry.added {
        return Err(RpcError::invalid_params(format!(
            "{} is not one added here; only its saved key can be forgotten",
            entry.name
        )));
    }
    crate::added_providers::remove(engine.home(), id)
        .map_err(|e| RpcError::internal(format!("cannot change providers.json: {e:#}")))?;
    // The key goes too: a provider added later under the same id must not find it.
    let key = auth::remove(engine.home(), id);
    engine.remove_provider(id);
    match key {
        Ok(_) => Ok(json!({ "removed": true })),
        Err(e) => Err(RpcError::internal(format!(
            "removed, but its key is still in auth.json: {e}"
        ))),
    }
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
        .provider_entries()
        .into_iter()
        .map(|e| e.id)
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
            if let Some(var) = engine.provider_entry(id).and_then(|e| e.api_key_env) {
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
                .provider_entry(id)
                .map(|e| e.name)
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
    async fn spare_keys_join_the_first_and_leave_one_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let base = provider("200 OK", r#"{"data":[{"id":"m1"}]}"#).await;
        let e = engine(dir.path(), &base);
        let login =
            |key: &str, spare: bool| json!({"providerId": "p", "apiKey": key, "spare": spare});
        for (key, spare) in [
            ("first-key-0001", false),
            ("spare-key-0002", true),
            ("spare-key-0003", true),
            ("new-first-0004", false),
        ] {
            handle(&e, LOGIN, &login(key, spare))
                .await
                .unwrap()
                .unwrap();
        }
        assert_eq!(
            auth::load_keys(dir.path())["p"],
            ["new-first-0004", "spare-key-0002", "spare-key-0003"]
        );
        let listed = handle(&e, PROVIDERS, &json!({})).await.unwrap().unwrap();
        let p = &listed["providers"][0];
        assert_eq!(p["spareKeys"], json!(["…0002", "…0003"]));
        assert!(!listed.to_string().contains("spare-key"));
        let r = handle(&e, LOGOUT, &json!({"providerId": "p", "spare": 0}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r["removed"], true);
        assert_eq!(
            auth::load_keys(dir.path())["p"],
            ["new-first-0004", "spare-key-0003"]
        );
        let listed = handle(&e, PROVIDERS, &json!({})).await.unwrap().unwrap();
        assert_eq!(listed["providers"][0]["spareKeys"], json!(["…0003"]));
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
    async fn a_provider_added_at_an_address_is_offered_and_kept_for_the_next_run() {
        let dir = tempfile::tempdir().unwrap();
        let base = provider("200 OK", r#"{"data":[{"id":"qwen"}]}"#).await;
        let e = engine(dir.path(), &base);
        let add_it = |key: Option<&str>| {
            let mut params =
                json!({"name": "My Lab", "apiType": "openai", "baseUrl": format!("{base}/")});
            if let Some(k) = key {
                params["apiKey"] = json!(k);
            }
            params
        };
        let r = handle(&e, ADD, &add_it(Some("lab-key")))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r["providerId"], "my-lab");
        assert_eq!(r["models"][0]["value"], "my-lab::qwen");
        assert_eq!(e.key_source("my-lab"), Some("saved"));
        assert!(e.connected("my-lab"));
        let all = handle(&e, PROVIDERS, &json!({})).await.unwrap().unwrap();
        assert!(all["providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["providerId"] == "my-lab"));
        assert!(!all.to_string().contains("lab-key"));
        // A second one of the same name gets its own id; one without a key is connected too.
        let r = handle(&e, ADD, &add_it(None)).await.unwrap().unwrap();
        assert_eq!(r["providerId"], "my-lab-2");
        assert!(e.connected("my-lab-2"));
        // The next run reads them back, with the key, and config.json is left alone.
        let next = crate::Config::load(dir.path()).unwrap();
        let lab = next.providers.iter().find(|p| p.id == "my-lab").unwrap();
        assert!(lab.saved.is_some());
        assert_eq!(lab.base_url, base);
        assert!(!dir.path().join("config.json").exists());

        // Removed, it is gone with its key, now and in the next run; one of the config file cannot be.
        let r = handle(&e, REMOVE, &json!({"providerId": "my-lab"}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r["removed"], true);
        assert!(e.provider_entry("my-lab").is_none());
        assert!(e.ready("my-lab").is_none());
        assert!(!auth::load(dir.path()).contains_key("my-lab"));
        let next = crate::Config::load(dir.path()).unwrap();
        assert!(!next.providers.iter().any(|p| p.id == "my-lab"));
        assert!(next.providers.iter().any(|p| p.id == "my-lab-2"));
        let r = handle(&e, REMOVE, &json!({"providerId": "p"}))
            .await
            .unwrap();
        assert!(r.is_err());
        assert!(e.provider_entry("p").is_some());
        // Added again, it is back under the same id.
        let r = handle(&e, ADD, &add_it(None)).await.unwrap().unwrap();
        assert_eq!(r["providerId"], "my-lab");
        assert!(e.provider_entry("my-lab").is_some());
    }

    #[tokio::test]
    async fn a_provider_of_an_earlier_run_removed_and_added_again_is_the_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let old = provider("200 OK", r#"{"data":[{"id":"a"}]}"#).await;
        let new = provider("200 OK", r#"{"data":[{"id":"b"}]}"#).await;
        crate::added_providers::add(dir.path(), "my-lab", "My Lab", "openai", &old).unwrap();
        auth::save(dir.path(), "my-lab", "old-key").unwrap();
        let e = Engine::new(crate::Config::load(dir.path()).unwrap(), None).unwrap();
        assert!(e.provider_entry("my-lab").unwrap().added);
        handle(&e, REMOVE, &json!({"providerId": "my-lab"}))
            .await
            .unwrap()
            .unwrap();
        let add = json!({"name": "My Lab", "apiType": "openai", "baseUrl": new});
        let r = handle(&e, ADD, &add).await.unwrap().unwrap();
        assert_eq!(r["providerId"], "my-lab");
        assert_eq!(e.ready("my-lab").unwrap().base_url, new);
        assert_eq!(e.key_source("my-lab"), Some("none"));
        let all = e.provider_entries();
        assert_eq!(all.iter().filter(|p| p.id == "my-lab").count(), 1);
    }

    #[tokio::test]
    async fn a_provider_that_cannot_be_reached_or_refuses_is_not_added() {
        let dir = tempfile::tempdir().unwrap();
        let refused = provider("401 Unauthorized", "{}").await;
        let e = engine(dir.path(), &refused);
        let add = |base: &str| json!({"name": "X", "apiType": "openai", "baseUrl": base});
        let r = handle(&e, ADD, &add(&refused)).await.unwrap().unwrap_err();
        assert!(
            r.to_string().contains("asks for a key") || format!("{r:?}").contains("asks for a key")
        );
        let r = handle(&e, ADD, &add("http://127.0.0.1:1/v1"))
            .await
            .unwrap();
        assert!(r.is_err());
        let r = handle(&e, ADD, &add("ftp://example.com")).await.unwrap();
        assert!(r.is_err());
        let r = handle(
            &e,
            ADD,
            &json!({"name": "X", "apiType": "gemini", "baseUrl": refused}),
        )
        .await
        .unwrap();
        assert!(r.is_err());
        assert!(!crate::added_providers::path(dir.path()).exists());
        assert!(e.provider_entry("x").is_none());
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
