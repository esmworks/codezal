//! Asking a provider which models a key can use. The same request tells whether the key works, so a key can be
//! checked before it is kept.

use std::time::Duration;

use serde_json::Value;

use crate::{ApiType, ProviderConfig};

#[derive(Debug, Clone, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    /// What the provider calls it, when that differs from the id.
    pub name: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum ListError {
    /// 401 or 403: the provider refused the key.
    Rejected,
    /// The provider answered, but not with a list of models: no such endpoint, another status, another shape.
    /// The key may still be good.
    Unavailable(String),
    /// The provider could not be reached.
    Unreachable(String),
    /// The request could not even be made: a header, the key among them, holds characters HTTP does not allow.
    Unusable,
}

impl std::fmt::Display for ListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ListError::Rejected => f.write_str("the provider refused this key"),
            ListError::Unavailable(why) => write!(f, "the provider lists no models ({why})"),
            ListError::Unreachable(why) => write!(f, "the provider could not be reached ({why})"),
            ListError::Unusable => {
                f.write_str("the key holds characters a request cannot carry; check it")
            }
        }
    }
}

/// Where the provider lists its models.
pub fn models_url(cfg: &ProviderConfig) -> String {
    let base = cfg.base_url.trim_end_matches('/');
    match cfg.api {
        // The Messages API lives under /v1; a base that already ends in it is used as it is.
        ApiType::Anthropic if base.ends_with("/v1") => format!("{base}/models?limit=1000"),
        ApiType::Anthropic => format!("{base}/v1/models?limit=1000"),
        // OpenRouter answers /models without a key, which would let any key through; /models/user needs one.
        _ if base.contains("openrouter.ai") => format!("{base}/models/user"),
        _ => format!("{base}/models"),
    }
}

/// The models `cfg` can use, which also checks its key. Messages are written here rather than taken from the
/// response body, so nothing the provider echoes back reaches the screen.
pub async fn list_models(
    http: &reqwest::Client,
    cfg: &ProviderConfig,
) -> Result<Vec<ModelInfo>, ListError> {
    let mut req = http
        .get(models_url(cfg))
        .timeout(Duration::from_secs(20))
        .header("accept", "application/json");
    for (k, v) in &cfg.headers {
        req = req.header(k, v);
    }
    if cfg.api == ApiType::Anthropic && !cfg.headers.contains_key("anthropic-version") {
        req = req.header("anthropic-version", crate::anthropic::API_VERSION);
    }
    let resp = req.send().await.map_err(|e| {
        if e.is_builder() {
            return ListError::Unusable;
        }
        ListError::Unreachable(if e.is_timeout() {
            "no answer in 20 seconds".into()
        } else if e.is_connect() {
            "no connection".into()
        } else {
            "the request failed".into()
        })
    })?;
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Err(ListError::Rejected);
    }
    if !resp.status().is_success() {
        return Err(ListError::Unavailable(format!("HTTP {status}")));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|_| ListError::Unavailable("the answer is not JSON".into()))?;
    parse(&body, cfg.api).ok_or_else(|| ListError::Unavailable("an unexpected answer".into()))
}

/// The models of a `{"data": [{"id": …}]}` answer, or of a bare array of them.
fn parse(body: &Value, api: ApiType) -> Option<Vec<ModelInfo>> {
    let items = body.get("data").unwrap_or(body).as_array()?;
    let mut out: Vec<ModelInfo> = items
        .iter()
        .filter_map(|m| {
            let id = m.get("id")?.as_str()?.to_string();
            let name = m
                .get("display_name")
                .or_else(|| m.get("name"))
                .and_then(Value::as_str)
                .filter(|n| *n != id)
                .map(str::to_string);
            Some(ModelInfo { id, name })
        })
        .collect();
    // Anthropic lists the newest first, which is the order worth keeping; the others list in no useful order.
    if api != ApiType::Anthropic {
        out.sort_by(|a, b| a.id.cmp(&b.id));
    }
    out.dedup_by(|a, b| a.id == b.id);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg(api: ApiType, base: &str) -> ProviderConfig {
        ProviderConfig::with_key("p", api, base, "k")
    }

    #[test]
    fn each_api_lists_its_models_where_it_keeps_them() {
        assert_eq!(
            models_url(&cfg(ApiType::Anthropic, "https://api.anthropic.com")),
            "https://api.anthropic.com/v1/models?limit=1000"
        );
        assert_eq!(
            models_url(&cfg(ApiType::Anthropic, "http://h/v1/")),
            "http://h/v1/models?limit=1000"
        );
        assert_eq!(
            models_url(&cfg(ApiType::Chat, "https://api.deepseek.com")),
            "https://api.deepseek.com/models"
        );
        assert_eq!(
            models_url(&cfg(ApiType::Chat, "https://openrouter.ai/api/v1")),
            "https://openrouter.ai/api/v1/models/user"
        );
    }

    #[test]
    fn reads_ids_and_names_in_either_shape() {
        let anthropic = json!({"data": [
            {"id": "claude-b", "display_name": "Claude B"},
            {"id": "claude-a", "display_name": "claude-a"}
        ], "has_more": false});
        assert_eq!(
            parse(&anthropic, ApiType::Anthropic).unwrap(),
            [
                ModelInfo {
                    id: "claude-b".into(),
                    name: Some("Claude B".into())
                },
                ModelInfo {
                    id: "claude-a".into(),
                    name: None
                }
            ]
        );
        let bare = json!([{"id": "z"}, {"id": "a"}, {"id": "a"}, {"object": "x"}]);
        let ids: Vec<_> = parse(&bare, ApiType::Chat)
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, ["a", "z"]);
        assert!(parse(&json!({"error": "no"}), ApiType::Chat).is_none());
    }
}
