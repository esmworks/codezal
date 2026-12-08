//! What each subscription tells of its plan's use, as the windows the plan's card shows.
//!
//! Claude's agent tells it in its usage news. The others' agents do not, so it is read from the vendor's own
//! program, which answers from its own sign-in: Codex's app server for ChatGPT, `agy usage` for Gemini. Codezal
//! reads no one's credentials either way.

use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use super::quota::Window;

/// How long a vendor's program may take to answer before it is left.
const WAIT: Duration = Duration::from_secs(20);

/// The windows in Claude's rate limit news: each of `unifiedWindows`, or, from a version without them, the one
/// the news is of. Its use is a share of one.
pub fn claude(info: &Value) -> Option<Vec<Window>> {
    let window = |kind: &str, w: &Value| {
        let id = match kind {
            "five_hour" => "fiveHour",
            "seven_day" => "weekly",
            _ => return None,
        };
        Some(Window {
            id: id.to_owned(),
            label: None,
            percent: (w["utilization"].as_f64()? * 100.0).clamp(0.0, 100.0),
            resets_at: w["resetsAt"].as_i64().map(|s| s * 1000),
            exceeded: w["status"].as_str() == Some("rejected"),
        })
    };
    let windows: Vec<Window> = match info["unifiedWindows"].as_object() {
        Some(all) => all.iter().filter_map(|(k, w)| window(k, w)).collect(),
        None => window(info["rateLimitType"].as_str()?, info)
            .into_iter()
            .collect(),
    };
    (!windows.is_empty()).then_some(windows)
}

/// How the plan's use of subscription `agent` is read, for one whose agent does not tell it; `None` for the rest.
pub fn reader(agent: &str) -> Option<fn() -> Option<Vec<Window>>> {
    match agent {
        "chatgpt" => Some(read_codex),
        "gemini" => Some(read_antigravity),
        _ => None,
    }
}

/// Asks Codex's app server for the account's rate limits.
fn read_codex() -> Option<Vec<Window>> {
    let mut child = crate::proc::command("codex")
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let output = child.stdout.take()?;
    let (send, got) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let Ok(m) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if m.get("id").is_some_and(|id| *id == 2) {
                let _ = send.send(m);
                return;
            }
        }
    });
    let asks = [
        json!({"id": 1, "method": "initialize",
               "params": {"clientInfo": {"name": "codezal", "version": env!("CARGO_PKG_VERSION")}}}),
        json!({"method": "initialized"}),
        json!({"id": 2, "method": "account/rateLimits/read"}),
    ];
    let sent = asks
        .iter()
        .try_for_each(|a| writeln!(input, "{a}").and_then(|()| input.flush()));
    let answer = sent.ok().and_then(|()| got.recv_timeout(WAIT).ok());
    let _ = child.kill();
    let _ = child.wait();
    codex(answer?.pointer("/result/rateLimits")?)
}

/// The windows of Codex's rate limits: its primary and secondary ones, named by how long they are.
fn codex(limits: &Value) -> Option<Vec<Window>> {
    let windows: Vec<Window> = ["primary", "secondary"]
        .iter()
        .filter_map(|k| {
            let w = &limits[k];
            let percent = w["usedPercent"].as_f64()?.clamp(0.0, 100.0);
            Some(Window {
                id: by_length(w["windowDurationMins"].as_i64()?).to_owned(),
                label: None,
                percent,
                resets_at: w["resetsAt"].as_i64().map(|s| s * 1000),
                exceeded: percent >= 100.0,
            })
        })
        .collect();
    (!windows.is_empty()).then_some(windows)
}

/// The card's name for a window `minutes` long.
fn by_length(minutes: i64) -> &'static str {
    if minutes <= 360 {
        "fiveHour"
    } else if minutes <= 10_080 {
        "weekly"
    } else {
        "monthly"
    }
}

/// Runs `agy usage --json`.
fn read_antigravity() -> Option<Vec<Window>> {
    let mut child = crate::proc::command("agy")
        .args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let output = child.stdout.take()?;
    let (send, got) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(serde_json::from_reader::<_, Value>(output).ok());
    });
    let answer = got.recv_timeout(WAIT).ok().flatten();
    let _ = child.kill();
    let _ = child.wait();
    antigravity(answer?.pointer("/command/data")?)
}

/// The windows of `agy usage`: each group's buckets, which tell what is left as a share of one. With more than one
/// group, each window is named by its group.
fn antigravity(data: &Value) -> Option<Vec<Window>> {
    let groups = data["groups"].as_array()?;
    let windows: Vec<Window> = groups
        .iter()
        .flat_map(|g| {
            let label = (groups.len() > 1)
                .then(|| g["name"].as_str().map(str::to_owned))
                .flatten();
            g["buckets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |b| {
                    let left = b["remaining_fraction"].as_f64()?.clamp(0.0, 1.0);
                    let id = match b["window"].as_str()? {
                        "weekly" => "weekly",
                        "monthly" => "monthly",
                        w if w.contains("hour") => "fiveHour",
                        _ => return None,
                    };
                    Some(Window {
                        id: id.to_owned(),
                        label: label.clone(),
                        percent: (1.0 - left) * 100.0,
                        resets_at: b["reset_time"]
                            .as_str()
                            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                            .map(|t| t.timestamp_millis()),
                        exceeded: left <= 0.0,
                    })
                })
        })
        .collect();
    (!windows.is_empty()).then_some(windows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_tells_its_windows_as_shares_of_one_and_in_seconds() {
        let w = claude(&json!({
            "status": "allowed", "resetsAt": 1_796_672_400, "rateLimitType": "five_hour",
            "unifiedWindows": {
                "five_hour": {"utilization": 0, "resetsAt": 1_796_672_400, "status": "allowed"},
                "seven_day": {"utilization": 0.56, "resetsAt": 1_796_810_400, "status": "rejected"},
                "overage": {"utilization": 0.1, "resetsAt": 1, "status": "allowed"},
            }
        }))
        .unwrap();
        assert_eq!(w.len(), 2);
        let week = w.iter().find(|w| w.id == "weekly").unwrap();
        assert!((week.percent - 56.0).abs() < 1e-9);
        assert_eq!(week.resets_at, Some(1_796_810_400_000));
        assert!(week.exceeded);
        // A version without the windows tells the one its news is of.
        let w = claude(&json!({"rateLimitType": "seven_day", "utilization": 0.2, "resetsAt": 5}))
            .unwrap();
        assert_eq!(w[0].id, "weekly");
        assert!(claude(&json!({"status": "allowed"})).is_none());
    }

    #[test]
    fn codex_names_its_windows_by_their_length() {
        let w = codex(&json!({
            "primary": {"usedPercent": 23, "windowDurationMins": 43_200, "resetsAt": 1_796_743_892},
            "secondary": {"usedPercent": 100, "windowDurationMins": 300, "resetsAt": null},
            "rateLimitReachedType": null,
        }))
        .unwrap();
        assert_eq!((w[0].id.as_str(), w[0].percent), ("monthly", 23.0));
        assert_eq!(w[0].resets_at, Some(1_796_743_892_000));
        assert_eq!(w[1].id, "fiveHour");
        assert!(w[1].exceeded && !w[0].exceeded);
        assert!(codex(&json!({"primary": null, "secondary": null})).is_none());
    }

    #[test]
    fn antigravity_tells_what_is_left_and_names_windows_by_group_when_there_are_several() {
        let bucket = |left: f64| json!({"window": "weekly", "remaining_fraction": left, "reset_time": "2026-12-14T07:04:57Z"});
        let w =
            antigravity(&json!({"groups": [{"name": "Gemini Models", "buckets": [bucket(0.96)]}]}))
                .unwrap();
        assert_eq!(w.len(), 1);
        assert!((w[0].percent - 4.0).abs() < 1e-9);
        assert_eq!(w[0].label, None);
        assert_eq!(w[0].resets_at, Some(1_797_231_897_000));
        let w = antigravity(&json!({"groups": [
            {"name": "Gemini Models", "buckets": [bucket(0.5)]},
            {"name": "Other Models", "buckets": [bucket(0.0)]},
        ]}))
        .unwrap();
        assert_eq!(w[1].label.as_deref(), Some("Other Models"));
        assert!(w[1].exceeded);
    }
}
