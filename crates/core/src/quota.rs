//! How much of its plan a provider still allows, for the providers that say: each limit window as the share of it
//! already used, and for providers that bill by credit, what is left. The request goes to the provider's own host
//! with the credential it already sends, so the key never travels anywhere new; a provider without such a report
//! is answered as unsupported rather than as a failure, and the client shows nothing for it.

use std::time::Duration;

use codezal_protocol::RpcError;
use reqwest::Url;
use serde_json::{json, Value};

use crate::Engine;

/// The longest a report may take; it only fills a card, so a slow one is given up rather than waited for.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A provider's report: where it is read from its base URL, how the key goes with it, and how it is read.
struct Report {
    provider: &'static str,
    path: &'static str,
    auth: Auth,
    read: fn(&Value) -> Option<Reading>,
}

/// How the key goes with a report's request.
#[derive(Clone, Copy)]
enum Auth {
    /// As the provider's model requests send it.
    AsTheProvider,
    /// The key alone in `Authorization`, without `Bearer`, which Z.ai's report asks for.
    BareKey,
}

const REPORTS: &[Report] = &[
    Report {
        provider: "opencode-go",
        path: "/zen/go/v1/usage",
        auth: Auth::AsTheProvider,
        read: opencode_go,
    },
    Report {
        provider: "openrouter",
        path: "/api/v1/key",
        auth: Auth::AsTheProvider,
        read: openrouter,
    },
    Report {
        provider: "deepseek",
        path: "/user/balance",
        auth: Auth::AsTheProvider,
        read: deepseek,
    },
    // Not in Z.ai's documents: the address and shape are those its coding plan's own usage tools read.
    Report {
        provider: "zai",
        path: "/api/monitor/usage/quota/limit",
        auth: Auth::BareKey,
        read: zai,
    },
];

/// What a report says.
#[derive(Debug, Default, PartialEq)]
struct Reading {
    windows: Vec<Window>,
    credit: Option<Credit>,
    balance: Option<Balance>,
    /// The plan's name, where the provider says it.
    plan: Option<String>,
}

/// Credit of a key that spends it (OpenRouter), in US dollars.
#[derive(Debug, PartialEq)]
struct Credit {
    /// What is left of the key's limit; none when it has no limit.
    remaining: Option<f64>,
    limit: Option<f64>,
    spent_this_month: Option<f64>,
}

/// An account's balance (DeepSeek).
#[derive(Debug, PartialEq)]
struct Balance {
    amount: f64,
    currency: String,
    /// Whether it is enough for requests.
    usable: bool,
}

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

/// `{providerId}`, or the provider in use without one. Answers `{providerId, name, supported, windows}`, with
/// `credit` (`{remaining, limit, spentThisMonth}`), `balance` (`{amount, currency, usable}`) and `plan` where the
/// provider reports them.
pub async fn quota(engine: &Engine, params: &Value) -> Result<Value, RpcError> {
    let id = match params.get("providerId").and_then(Value::as_str) {
        Some(id) => id.to_owned(),
        None => engine
            .active_provider()
            .ok_or_else(|| RpcError::invalid_params("no provider is in use"))?,
    };
    let name = engine
        .provider_entry(&id)
        .map_or_else(|| id.clone(), |e| e.name);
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
    match report.auth {
        Auth::AsTheProvider => {
            for (k, v) in &cfg.headers {
                req = req.header(k, v);
            }
        }
        Auth::BareKey => {
            let key = cfg.headers.iter().find_map(|(k, v)| {
                if k.eq_ignore_ascii_case("authorization") {
                    Some(v.strip_prefix("Bearer ").unwrap_or(v))
                } else if k.eq_ignore_ascii_case("x-api-key") {
                    Some(v.as_str())
                } else {
                    None
                }
            });
            if let Some(key) = key {
                req = req.header("authorization", key);
            }
        }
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
    let reading = (report.read)(&body).ok_or_else(|| {
        RpcError::internal(format!("`{id}` sent a limit report of an unknown shape"))
    })?;
    Ok(answer(&id, &name, &reading))
}

/// A reading as the client gets it.
fn answer(id: &str, name: &str, reading: &Reading) -> Value {
    let windows: Vec<Value> = reading
        .windows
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
    let mut out = serde_json::Map::new();
    out.insert("providerId".into(), json!(id));
    out.insert("name".into(), json!(name));
    out.insert("supported".into(), json!(true));
    out.insert("windows".into(), json!(windows));
    if let Some(c) = &reading.credit {
        out.insert(
            "credit".into(),
            json!({
                "remaining": c.remaining,
                "limit": c.limit,
                "spentThisMonth": c.spent_this_month,
            }),
        );
    }
    if let Some(b) = &reading.balance {
        out.insert(
            "balance".into(),
            json!({ "amount": b.amount, "currency": b.currency, "usable": b.usable }),
        );
    }
    if let Some(p) = &reading.plan {
        out.insert("plan".into(), json!(p));
    }
    Value::Object(out)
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
fn opencode_go(body: &Value) -> Option<Reading> {
    Some(Reading {
        windows: opencode_go_windows(body)?,
        ..Default::default()
    })
}

fn opencode_go_windows(body: &Value) -> Option<Vec<Window>> {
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

/// OpenRouter: `{data: {limit, limit_remaining, usage_monthly, usage}}`, in US dollars; a key without a limit
/// has `null` for both limit fields.
fn openrouter(body: &Value) -> Option<Reading> {
    let d = body.get("data")?;
    let remaining = d.get("limit_remaining").and_then(number);
    let spent = d
        .get("usage_monthly")
        .or_else(|| d.get("usage"))
        .and_then(number);
    if remaining.is_none() && spent.is_none() {
        return None;
    }
    Some(Reading {
        credit: Some(Credit {
            remaining,
            limit: d.get("limit").and_then(number),
            spent_this_month: spent,
        }),
        ..Default::default()
    })
}

/// DeepSeek: `{is_available, balance_infos: [{currency, total_balance}]}`, amounts written as text; the dollar
/// balance when there is one, else the first.
fn deepseek(body: &Value) -> Option<Reading> {
    let infos = body.get("balance_infos")?.as_array()?;
    let currency = |i: &Value| {
        i.get("currency")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let pick = infos
        .iter()
        .find(|i| currency(i).as_deref() == Some("USD"))
        .or_else(|| infos.first())?;
    Some(Reading {
        balance: Some(Balance {
            amount: pick.get("total_balance").and_then(number)?,
            currency: currency(pick).unwrap_or_else(|| "USD".into()),
            usable: body
                .get("is_available")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }),
        ..Default::default()
    })
}

/// Z.ai's coding plan: `{data: {level, limits: [{type, unit, number, percentage, nextResetTime}]}}`. The token
/// limits are the five-hour window (unit 3, number 5) and the week (unit 6, number 1), or failing those marks, the
/// first two token limits in turn. The monthly limit on tool calls is left out: a client would show it as the
/// month's tokens.
fn zai(body: &Value) -> Option<Reading> {
    let data = body.get("data")?;
    let tokens: Vec<&Value> = data
        .get("limits")?
        .as_array()?
        .iter()
        .filter(|l| l.get("type").and_then(Value::as_str) == Some("TOKENS_LIMIT"))
        .collect();
    let marked = |unit: f64, n: f64| {
        tokens.iter().copied().find(|l| {
            l.get("unit").and_then(number) == Some(unit)
                && l.get("number").and_then(number) == Some(n)
        })
    };
    let five = marked(3.0, 5.0).or_else(|| tokens.first().copied());
    let week = marked(6.0, 1.0)
        .or_else(|| tokens.get(1).copied())
        .filter(|w| !five.is_some_and(|f| std::ptr::eq(f, *w)));
    let window = |id: &'static str, l: Option<&Value>| {
        let l = l?;
        let percent = l.get("percentage").and_then(number).filter(|p| *p >= 0.0)?;
        Some(Window {
            id,
            percent: percent.min(100.0),
            resets_at: l.get("nextResetTime").and_then(epoch_ms),
            exceeded: percent >= 100.0,
        })
    };
    let windows: Vec<Window> = [window("fiveHour", five), window("weekly", week)]
        .into_iter()
        .flatten()
        .collect();
    if windows.is_empty() {
        return None;
    }
    Some(Reading {
        windows,
        plan: data
            .get("level")
            .and_then(Value::as_str)
            .map(str::to_string),
        ..Default::default()
    })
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
        let w = opencode_go_windows(&body).unwrap();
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
        assert_eq!(opencode_go_windows(&json!({"usage": {}})), None);
        assert_eq!(opencode_go_windows(&json!({"error": "no"})), None);
        let odd = json!({"usage": {"rolling": {"percent": 140}, "weekly": {"note": "x"}}});
        assert_eq!(
            opencode_go_windows(&odd).unwrap(),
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

    #[test]
    fn openrouter_gives_its_credit() {
        let body = json!({"data": {"limit": 100, "limit_remaining": 74.5, "usage": 90, "usage_monthly": 25.5}});
        let r = openrouter(&body).unwrap();
        assert_eq!(
            answer("openrouter", "OpenRouter", &r)["credit"],
            json!({"remaining": 74.5, "limit": 100.0, "spentThisMonth": 25.5})
        );
        // No limit on the key: nothing remains to show, what it spent does.
        let r = openrouter(&json!({"data": {"limit": null, "limit_remaining": null, "usage": 3}}))
            .unwrap();
        assert_eq!(r.credit.unwrap().remaining, None);
        assert_eq!(openrouter(&json!({"data": {}})), None);
        assert_eq!(openrouter(&json!({"error": {"code": 401}})), None);
    }

    #[test]
    fn deepseek_gives_its_dollar_balance_first() {
        let body = json!({"is_available": false, "balance_infos": [
            {"currency": "CNY", "total_balance": "110.00"},
            {"currency": "USD", "total_balance": "3.50"},
        ]});
        assert_eq!(
            deepseek(&body).unwrap().balance,
            Some(Balance {
                amount: 3.5,
                currency: "USD".into(),
                usable: false
            })
        );
        let cny = json!({"balance_infos": [{"currency": "CNY", "total_balance": "110.00"}]});
        let b = deepseek(&cny).unwrap().balance.unwrap();
        assert_eq!(
            (b.amount, b.currency.as_str(), b.usable),
            (110.0, "CNY", true)
        );
        assert_eq!(deepseek(&json!({"balance_infos": []})), None);
    }

    #[test]
    fn zai_gives_its_token_windows_and_plan() {
        let body = json!({"data": {"level": "pro", "limits": [
            {"type": "TIME_LIMIT", "unit": 5, "number": 1, "percentage": 40},
            {"type": "TOKENS_LIMIT", "unit": 6, "number": 1, "percentage": 12.5, "nextResetTime": 1_765_000_000_000_i64},
            {"type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 130},
        ]}});
        let r = zai(&body).unwrap();
        assert_eq!(r.plan.as_deref(), Some("pro"));
        assert_eq!(
            r.windows,
            vec![
                Window {
                    id: "fiveHour",
                    percent: 100.0,
                    resets_at: None,
                    exceeded: true
                },
                Window {
                    id: "weekly",
                    percent: 12.5,
                    resets_at: Some(1_765_000_000_000),
                    exceeded: false
                },
            ]
        );
        // One unmarked token limit is the five hours, not the week as well.
        let one = json!({"data": {"limits": [{"type": "TOKENS_LIMIT", "percentage": 5}]}});
        assert_eq!(zai(&one).unwrap().windows.len(), 1);
        assert_eq!(zai(&json!({"data": {"limits": []}})), None);
    }
}
