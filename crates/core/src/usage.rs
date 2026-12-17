//! The usage ledger: one line per model call in `usage.jsonl` in the Codezal home, with its tokens and, when the
//! model's price is known, its cost. A session's file keeps only its running total, and only for priced models;
//! the ledger keeps every call, so tokens of models without a price are counted too and a client can sum them by
//! day and by model ([`summary`]). Every Codezal process appends to the same file, each line in one write.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::prices::Tokens;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Call {
    /// When it ended, in milliseconds since the epoch.
    pub at: i64,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub model: String,
    pub input: u64,
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
    /// What it cost, when the model's price is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<f64>,
}

impl Call {
    pub fn new(
        session: &str,
        provider: Option<&str>,
        model: &str,
        t: Tokens,
        usd: Option<f64>,
    ) -> Call {
        Call {
            at: chrono::Utc::now().timestamp_millis(),
            session: session.to_string(),
            provider: provider.map(str::to_string),
            model: model.to_string(),
            input: t.input,
            output: t.output,
            cache_read: t.cache_read,
            cache_write: t.cache_write,
            usd,
        }
    }
}

fn path(home: &Path) -> PathBuf {
    home.join("usage.jsonl")
}

/// Adds a call to the ledger. A failure is logged, not returned: a call already made is not undone by it.
pub fn record(home: &Path, call: &Call) {
    let write = || -> std::io::Result<()> {
        let mut line = serde_json::to_string(call)?;
        line.push('\n');
        std::fs::create_dir_all(home)?;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path(home))?;
        // One write per line, so lines from two processes do not interleave.
        f.write_all(line.as_bytes())
    };
    if let Err(e) = write() {
        tracing::error!("cannot add to the usage ledger: {e}");
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sum {
    pub calls: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub usd: f64,
    /// Calls of models without a known price, whose cost `usd` leaves out.
    pub unpriced: u64,
}

impl Sum {
    fn add(&mut self, c: &Call) {
        self.calls += 1;
        self.input += c.input;
        self.output += c.output;
        self.cache_read += c.cache_read;
        self.cache_write += c.cache_write;
        match c.usd {
            Some(u) => self.usd += u,
            None => self.unpriced += 1,
        }
    }
}

fn day_of(at: i64) -> Option<NaiveDate> {
    Local
        .timestamp_millis_opt(at)
        .single()
        .map(|t: DateTime<Local>| t.date_naive())
}

/// The ledger summed up to `today`, in local days: `today`, the calendar month (`month`, and `models` for it, the
/// most costly first), and `days`, each of the last `days` days, oldest first, with nothing missing.
pub fn summary_of(text: &str, today: NaiveDate, days: u32) -> Value {
    let first = today - Duration::days(i64::from(days.max(1)) - 1);
    let month_start = today.with_day(1).unwrap_or(today);
    let mut by_day: BTreeMap<NaiveDate, Sum> = BTreeMap::new();
    let mut models: BTreeMap<(String, String), Sum> = BTreeMap::new();
    let (mut day, mut month) = (Sum::default(), Sum::default());
    for line in text.lines() {
        let Ok(c) = serde_json::from_str::<Call>(line) else {
            continue;
        };
        let Some(d) = day_of(c.at) else {
            continue;
        };
        if d > today {
            continue;
        }
        if d >= first {
            by_day.entry(d).or_default().add(&c);
        }
        if d == today {
            day.add(&c);
        }
        if d >= month_start {
            month.add(&c);
            models
                .entry((c.provider.clone().unwrap_or_default(), c.model.clone()))
                .or_default()
                .add(&c);
        }
    }
    let days: Vec<Value> = (0..days.max(1))
        .map(|n| {
            let d = first + Duration::days(i64::from(n));
            json!({ "date": d.to_string(), "sum": by_day.remove(&d).unwrap_or_default() })
        })
        .collect();
    let mut models: Vec<(String, String, Sum)> =
        models.into_iter().map(|((p, m), s)| (p, m, s)).collect();
    models.sort_by(|a, b| {
        b.2.usd
            .total_cmp(&a.2.usd)
            .then((b.2.input + b.2.output).cmp(&(a.2.input + a.2.output)))
    });
    json!({
        "today": day,
        "month": month,
        "monthStart": month_start.to_string(),
        "days": days,
        "models": models
            .into_iter()
            .map(|(p, m, s)| json!({ "provider": if p.is_empty() { Value::Null } else { json!(p) }, "model": m, "sum": s }))
            .collect::<Vec<_>>(),
    })
}

/// The ledger summed for today in the machine's time zone; see [`summary_of`].
pub fn summary(home: &Path, days: u32) -> Value {
    let text = std::fs::read_to_string(path(home)).unwrap_or_default();
    summary_of(&text, Local::now().date_naive(), days)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, m: u32, d: u32, h: u32) -> i64 {
        Local
            .with_ymd_and_hms(y, m, d, h, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis()
    }

    fn call(at: i64, model: &str, usd: Option<f64>) -> String {
        let t = Tokens {
            input: 100,
            output: 10,
            cache_read: 5,
            cache_write: 0,
            hour: false,
        };
        let mut c = Call::new("s", Some("p"), model, t, usd);
        c.at = at;
        serde_json::to_string(&c).unwrap()
    }

    #[test]
    fn calls_are_summed_by_day_month_and_model_unpriced_ones_counted_apart() {
        let text = [
            call(at(2026, 11, 30, 12), "a", Some(1.0)),
            call(at(2026, 12, 1, 9), "a", Some(0.5)),
            call(at(2026, 12, 8, 9), "b", None),
            call(at(2026, 12, 8, 10), "a", Some(0.25)),
            call(at(2026, 12, 9, 10), "a", Some(9.0)),
            "not json".into(),
        ]
        .join("\n");
        let today = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let v = summary_of(&text, today, 10);
        assert_eq!(v["today"]["calls"], 2);
        assert_eq!(v["today"]["unpriced"], 1);
        assert_eq!(v["today"]["usd"], 0.25);
        assert_eq!(v["month"]["calls"], 3);
        assert_eq!(v["month"]["usd"], 0.75);
        assert_eq!(v["month"]["input"], 300);
        let days = v["days"].as_array().unwrap();
        assert_eq!(days.len(), 10);
        assert_eq!(days[0]["date"], "2026-11-29");
        assert_eq!(days[1]["sum"]["usd"], 1.0);
        assert_eq!(days[9]["sum"]["calls"], 2);
        let models = v["models"].as_array().unwrap();
        assert_eq!(models[0]["model"], "a");
        assert_eq!(models[0]["sum"]["calls"], 2);
        assert_eq!(models[1]["sum"]["unpriced"], 1);
    }

    #[test]
    fn a_call_is_added_as_one_line() {
        let tmp = tempfile::tempdir().unwrap();
        let t = Tokens {
            input: 1,
            output: 2,
            cache_read: 0,
            cache_write: 0,
            hour: false,
        };
        record(tmp.path(), &Call::new("s", None, "m", t, None));
        record(tmp.path(), &Call::new("s", None, "m", t, Some(0.1)));
        let text = std::fs::read_to_string(path(tmp.path())).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert_eq!(summary(tmp.path(), 1)["today"]["calls"], 2);
    }
}
