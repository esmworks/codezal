//! How much of its plan a provider still allows, for the providers that say: each limit window as the share of it
//! already used. The request goes to the provider's own host with the credential it already sends, so the key
//! never travels anywhere new; a provider without such a report is answered as unsupported rather than as a
//! failure, and the client shows nothing for it.

use std::time::Duration;

use codezal_protocol::RpcError;
use reqwest::Url;
use serde_json::{json, Value};

use crate::Engine;

/// The longest a report may take; it only fills a card, so a slow one is given up rather than waited for.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A provider's report: where it is read from its base URL, and how it is read.
struct Report {
    provider: &'static str,
    path: &'static str,
    read: fn(&Value) -> Option<Vec<Window>>,
}

const REPORTS: &[Report] = &[Report {
    provider: "opencode-go",
    path: "/zen/go/v1/usage",
    read: opencode_go,
}];

/// One limit: `id` is fiveHour, weekly or monthly.
#[derive(Debug, PartialEq)]
struct Window {
    id: &'static str,
    percent: f64,
    /// When the window starts over, in epoch milliseconds.
    resets_at: Option<i64>,
    /// The limit is reached; requests fail until it starts over.
    exceeded: bool,
}

/// `{providerId}`, or the provider in use without one. Answers `{providerId, name, supported, windows}`.
pub async fn quota(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let id = match params.get("providerId").and_then(Value::as_str) {
        Some(id) => id.to_owned(),
        None => engine
            .active_provider()
            .ok_or_else(|| RpcError::invalid_params("no provider is in use"))?,
    };
    let name = engine
        .config
        .providers
        .iter()
        .find(|e| e.id == id)
        .map_or_else(|| id.clone(), |e| e.name.clone());
    let unsupported = json!({ "providerId": id, "name": name, "supported": false, "windows": [] });
    let Some(report) = REPORTS.iter().find(|r| r.provider == id) else {
        return Ok(unsupported);
    };
    let Some(cfg) = engine.ready(&id) else {
        return Ok(unsupported);
    };
    let url = report_url(&cfg.base_url, report.path)
        .ok_or_else(|| RpcError::internal(format!("`{id}` has no base URL to ask")))?;
    let mut req = engine
        .http
        .get(url)
        .timeout(TIMEOUT)
        .header("accept", "application/json");
    for (k, v) in &cfg.headers {
        req = req.header(k, v);
    }
    // Messages are written here rather than taken from the answer, so nothing the provider echoes reaches the
    // screen.
    let resp = req
        .send()
        .await
        .map_err(|_| RpcError::internal(format!("`{id}` did not answer about its limits")))?;
    if !resp.status().is_success() {
        return Err(RpcError::internal(format!(
            "`{id}` refused to report its limits ({})",
            resp.status().as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|_| RpcError::internal(format!("`{id}` sent a limit report that is not JSON")))?;
    let windows = (report.read)(&body).ok_or_else(|| {
        RpcError::internal(format!("`{id}` sent a limit report of an unknown shape"))
    })?;
    let windows: Vec<Value> = windows
        .iter()
        .map(|w| {
            json!({
                "id": w.id,
                "percent": w.percent,
                "resetsAt": w.resets_at,
                "exceeded": w.exceeded,
            })
        })
        .collect();
    Ok(json!({ "providerId": id, "name": name, "supported": true, "windows": windows }))
}

/// The report's address on the host of `base`: a provider set up against another host is asked there.
fn report_url(base: &str, path: &str) -> Option<Url> {
    let mut u = Url::parse(base).ok()?;
    u.host()?;
    u.set_path(path);
    u.set_query(None);
    u.set_fragment(None);
    Some(u)
}

/// OpenCode Go: `{usage: {rolling, weekly, monthly}}`, each `{status, percent, resetsAt}`; a rate-limited window
/// is full whatever its percent says.
fn opencode_go(body: &Value) -> Option<Vec<Window>> {
    let usage = body.get("usage")?.as_object()?;
    let windows: Vec<Window> = [
        ("rolling", "fiveHour"),
        ("weekly", "weekly"),
        ("monthly", "monthly"),
    ]
    .into_iter()
    .filter_map(|(name, id)| {
        let w = usage.get(name)?;
        let status = w.get("status").and_then(Value::as_str);
        let percent = w.get("percent").and_then(number);
        if status.is_none() && percent.is_none() {
            return None;
        }
        let exceeded = status == Some("rate-limited");
        Some(Window {
            id,
            percent: if exceeded {
                100.0
            } else {
                percent.unwrap_or(0.0).clamp(0.0, 100.0)
            },
            resets_at: w.get("resetsAt").and_then(epoch_ms),
            exceeded,
        })
    })
    .collect();
    (!windows.is_empty()).then_some(windows)
}

/// A number, or a number written as text.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

/// A moment as epoch milliseconds, from milliseconds, seconds or an RFC 3339 time.
fn epoch_ms(v: &Value) -> Option<i64> {
    if let Some(n) = number(v) {
        return Some(if n < 1e12 {
            (n * 1000.0).round()
        } else {
            n.round()
        } as i64);
    }
    let s = v.as_str()?;
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opencode_go_report_gives_its_three_windows() {
        let body = json!({"usage": {
            "rolling": {"status": "ok", "percent": 0, "resetsAt": 1_765_000_000},
            "weekly": {"status": "ok", "percent": "5.4", "resetsAt": "2026-12-08T00:00:00Z"},
            "monthly": {"status": "rate-limited", "percent": 97, "resetsAt": 1_765_000_000_123_i64},
        }});
        let w = opencode_go(&body).unwrap();
        assert_eq!(
            w,
            vec![
                Window {
                    id: "fiveHour",
                    percent: 0.0,
                    resets_at: Some(1_765_000_000_000),
                    exceeded: false
                },
                Window {
                    id: "weekly",
                    percent: 5.4,
                    resets_at: Some(1_796_688_000_000),
                    exceeded: false
                },
                Window {
                    id: "monthly",
                    percent: 100.0,
                    resets_at: Some(1_765_000_000_123),
                    exceeded: true
                },
            ]
        );
    }

    #[test]
    fn a_report_without_windows_is_of_an_unknown_shape() {
        assert_eq!(opencode_go(&json!({"usage": {}})), None);
        assert_eq!(opencode_go(&json!({"error": "no"})), None);
        let odd = json!({"usage": {"rolling": {"percent": 140}, "weekly": {"note": "x"}}});
        assert_eq!(
            opencode_go(&odd).unwrap(),
            vec![Window {
                id: "fiveHour",
                percent: 100.0,
                resets_at: None,
                exceeded: false
            }]
        );
    }

    #[test]
    fn the_report_is_asked_of_the_providers_own_host() {
        let u = report_url(
            "https://opencode.ai/inference/go/openai/v1?x=1",
            "/zen/go/v1/usage",
        )
        .unwrap();
        assert_eq!(u.as_str(), "https://opencode.ai/zen/go/v1/usage");
        let local = report_url("http://127.0.0.1:4000/v1", "/zen/go/v1/usage").unwrap();
        assert_eq!(local.as_str(), "http://127.0.0.1:4000/zen/go/v1/usage");
        assert_eq!(report_url("not a url", "/x"), None);
    }
}
