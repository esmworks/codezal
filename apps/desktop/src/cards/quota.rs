//! The plan's card: how much of each limit window the chat's provider has used and when it starts over, for the
//! providers that report it. It is asked for when a chat opens or its model moves to another provider, and again
//! after a turn, at most once a minute; a provider without a report, a codezal too old to ask, or a failed answer
//! leaves no card.
//!
//! Another agent is not asked. What its subscription tells of its plan (see [`super::plans`]), in its usage news
//! or from the vendor's own program, read as the chat opens and after a turn at most once a minute, is kept on
//! disk too, so a chat with it shows the card before anything new is told.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::TimeZone;
use rune::{El, col, el, row, text};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use session_view::palette::Pal;

use super::{State, card, plans, rule, style, title};
use crate::agent::Ask;
use crate::host::Host;
use crate::panel::work::Pending;
use crate::{choices, words};

/// The least time between two reports of the same provider.
const EVERY_MS: i64 = 60_000;

#[derive(Default)]
pub struct Quota {
    /// The provider last asked about (`None`, the one in use), and when.
    asked: Option<(Option<String>, i64)>,
    pub waiting: bool,
    /// A turn ended since the last report.
    pub stale: bool,
    /// The last report, of the provider it was asked about.
    got: Option<(Option<String>, Report)>,
    /// The last that each other agent told of its plan, by the agent's name.
    agents: HashMap<String, Report>,
    /// Where `agents` is kept.
    file: Option<PathBuf>,
    /// When each other agent's plan was last read from its vendor's program.
    read: HashMap<String, i64>,
    /// A read on its way, of the agent named.
    reading: Option<(String, Pending<Option<Vec<Window>>>)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Report {
    name: String,
    windows: Vec<Window>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub id: String,
    /// The window's name when the plan has several of the same length, such as one for each group of models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub percent: f64,
    /// Milliseconds since the epoch.
    pub resets_at: Option<i64>,
    pub exceeded: bool,
}

impl Report {
    /// The report at `now`: a window that has started again since is unused, as no use was told of it yet.
    fn as_of(&self, now: i64) -> Report {
        let mut r = self.clone();
        for w in &mut r.windows {
            if w.resets_at.is_some_and(|at| at <= now) {
                w.percent = 0.0;
                w.exceeded = false;
            }
        }
        r
    }
}

impl Quota {
    /// Reads what the other agents last told of their plans from `file`, which keeps it from now on.
    pub fn load(&mut self, file: Option<PathBuf>) {
        self.agents = file
            .as_deref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.file = file;
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Err(e) = std::fs::write(file, serde_json::to_vec(&self.agents).unwrap_or_default()) {
            eprintln!("codezal-desktop: could not keep the plan's use: {e}");
        }
    }
}

/// Takes what another agent's usage news `meta` tells of its plan, of a session of agent `agent`.
pub fn told(s: &mut Host, session: &str, meta: &Value) {
    let Some(agent) = s.pool.sessions.get(session).cloned() else {
        return;
    };
    if let Some(windows) = plans::claude(&meta["_claude/rateLimit"]) {
        // The news may tell of one window only, so the others stay as last told.
        keep(&mut s.cards.quota, agent, windows, false);
    }
}

/// Keeps `windows` of agent `agent`'s plan: in place of all it had when `whole`, else of those of the same names.
fn keep(q: &mut Quota, agent: String, windows: Vec<Window>, whole: bool) {
    let name = codezal_client::Subscription::named(&agent)
        .map_or_else(|| agent.clone(), |s| s.title.to_owned());
    let report = q.agents.entry(agent).or_insert_with(|| Report {
        name,
        windows: Vec::new(),
    });
    let before = report.windows.clone();
    if whole {
        report.windows.clear();
    }
    for w in windows {
        match report
            .windows
            .iter_mut()
            .find(|o| o.id == w.id && o.label == w.label)
        {
            Some(o) => *o = w,
            None => report.windows.push(w),
        }
    }
    // The shorter window first, as Codezal's own providers have them.
    report.windows.sort_by_key(|w| match w.id.as_str() {
        "fiveHour" => 0,
        "weekly" => 1,
        _ => 2,
    });
    if report.windows != before {
        q.save();
    }
}

/// Reads the plan of the chat's agent from its vendor's program, for a subscription whose agent does not tell it:
/// when the chat opens, and after a turn at most once a minute.
fn read_agent(s: &mut Host) {
    if let Some(got) = arrived_read(&mut s.cards.quota) {
        let (agent, windows) = got;
        if let Some(windows) = windows {
            keep(&mut s.cards.quota, agent, windows, true);
        }
    }
    let Some(agent) = s.chat_agent.clone() else {
        return;
    };
    let Some(read) = plans::reader(&agent) else {
        return;
    };
    let q = &s.cards.quota;
    let due = q.reading.is_none()
        && match q.read.get(&agent) {
            None => true,
            Some(at) => q.stale && s.now_ms - at >= EVERY_MS,
        };
    // The config file may run another program under the subscription's name, which is not the vendor's.
    if !due || crate::agents::configured(&agent) {
        return;
    }
    let q = &mut s.cards.quota;
    q.read.insert(agent.clone(), s.now_ms);
    q.stale = false;
    q.reading = Some((agent, Pending::spawn(s.waker.as_ref(), read)));
}

fn arrived_read(q: &mut Quota) -> Option<(String, Option<Vec<Window>>)> {
    let (agent, pending) = q.reading.as_ref()?;
    let windows = pending.take()?;
    let agent = agent.clone();
    q.reading = None;
    Some((agent, windows))
}

/// The provider of the open chat's model; `None` for the one in use when the model does not name it, which codezal
/// leaves out while only one provider is connected.
fn provider(s: &Host) -> Option<Option<String>> {
    let (_, c) = choices::current(s)?;
    let model = c.model.as_ref()?;
    Some(model.current.split_once("::").map(|(p, _)| p.to_owned()))
}

/// Asks for a report when the chat's provider is not the one last asked about, or a turn has ended and the last
/// report is a minute old.
pub fn tick(s: &mut Host) {
    if s.foreign() {
        return read_agent(s);
    }
    if s.on_home() || s.cards.quota.waiting {
        return;
    }
    let Some(want) = provider(s) else { return };
    let q = &s.cards.quota;
    let due = match &q.asked {
        None => true,
        Some((asked, at)) => *asked != want || (q.stale && s.now_ms - at >= EVERY_MS),
    };
    if !due {
        return;
    }
    let q = &mut s.cards.quota;
    q.asked = Some((want.clone(), s.now_ms));
    q.waiting = true;
    q.stale = false;
    s.ask(Ask::Quota { provider: want });
}

/// The answer to [`Ask::Quota`].
pub fn taken(s: &mut Host, provider: Option<String>, result: Result<Value, String>) {
    let q = &mut s.cards.quota;
    q.waiting = false;
    q.got = result.ok().and_then(|v| read(&v)).map(|r| (provider, r));
}

fn read(v: &Value) -> Option<Report> {
    if v["supported"].as_bool() != Some(true) {
        return None;
    }
    let windows: Vec<Window> = v["windows"]
        .as_array()?
        .iter()
        .filter_map(|w| {
            Some(Window {
                id: w["id"].as_str()?.to_owned(),
                label: None,
                percent: w["percent"].as_f64()?.clamp(0.0, 100.0),
                resets_at: w["resetsAt"].as_i64(),
                exceeded: w["exceeded"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    (!windows.is_empty()).then(|| Report {
        name: v["name"].as_str().unwrap_or_default().to_owned(),
        windows,
    })
}

pub fn view(s: &Host, p: &Pal) -> Option<El> {
    let report = match &s.chat_agent {
        Some(agent) => s.cards.quota.agents.get(agent)?,
        None => {
            let (of, report) = s.cards.quota.got.as_ref()?;
            // A report of another chat's provider is not this chat's.
            if provider(s).as_ref() != Some(of) {
                return None;
            }
            report
        }
    };
    let report = &report.as_of(s.now_ms);
    let head = vec![
        title(p, words::quota()),
        text(report.name.clone())
            .font(style(14.0, 400.0))
            .color(p.faint)
            .truncate()
            .min_w(0.0),
    ];
    let mut body = Vec::new();
    if !s.cards.quota_shut {
        let mut list = col().w_full().px(14.0).pt(8.0).pb(10.0).gap(6.0);
        for w in &report.windows {
            list = list.child(line(p, w, s.now_ms));
        }
        for w in report.windows.iter().filter(|w| w.exceeded) {
            list = list.child(
                text(words::quota_full(&window_name(w)))
                    .font(style(13.0, 400.0))
                    .color(p.danger)
                    .wrap()
                    .w_full(),
            );
        }
        body.push(rule(p));
        body.push(list);
    }
    Some(card(
        p,
        "quota",
        head,
        None,
        s.cards.quota_shut,
        |c: &mut State| c.quota_shut = !c.quota_shut,
        body,
    ))
}

fn window_name(w: &Window) -> String {
    if let Some(label) = &w.label {
        return label.clone();
    }
    match w.id.as_str() {
        "fiveHour" => words::five_hours(),
        "weekly" => words::week(),
        _ => words::month(),
    }
    .to_owned()
}

/// When a window starts over, or none once it already has or the provider did not say.
fn reset_at(w: &Window, now: i64) -> Option<String> {
    let at = w.resets_at.filter(|ms| *ms > now)?;
    let local = chrono::Local.timestamp_millis_opt(at).single()?;
    Some(words::quota_resets(
        &local.format("%d.%m %H:%M").to_string(),
    ))
}

/// A window: its name, a bar filled to its share, the share, and when it starts over.
fn line(p: &Pal, w: &Window, now: i64) -> El {
    let tone = if w.percent >= 80.0 {
        p.danger
    } else if w.percent >= 50.0 {
        p.warning
    } else {
        p.success
    };
    let used = w.percent as f32;
    let bar = row()
        .grow(1.0)
        .min_w(0.0)
        .h(6.0)
        .radius(3.0)
        .fill(p.hover)
        .clip_rounded(3.0)
        .child(el().grow(used).h_full().radius(3.0).fill(tone))
        .child(el().grow(100.0 - used).h_full());
    let mut cell = col()
        .key(format!("quota-{}", w.id))
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    text(window_name(w))
                        .font(style(14.0, 400.0))
                        .color(p.muted)
                        .truncate()
                        .w(64.0),
                )
                .child(bar)
                .child(
                    row().w(40.0).child(el().grow(1.0)).child(
                        text(words::percent(w.percent.round() as u32))
                            .font(style(14.0, 400.0))
                            .color(p.text),
                    ),
                ),
        );
    if let Some(at) = reset_at(w, now) {
        cell = cell.child(text(at).font(style(12.0, 400.0)).color(p.faint).w_full());
    }
    cell
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_supported_report_with_windows_makes_a_card() {
        assert!(read(&json!({"supported": false, "windows": []})).is_none());
        assert!(read(&json!({"supported": true, "windows": []})).is_none());
        let r = read(&json!({"supported": true, "name": "OpenCode Go", "windows": [
            {"id": "fiveHour", "percent": 0.0, "resetsAt": null, "exceeded": false},
            {"id": "weekly", "percent": 140.0, "resetsAt": 1_765_000_000_000_i64, "exceeded": true},
            {"percent": 3.0},
        ]}))
        .unwrap();
        assert_eq!(r.name, "OpenCode Go");
        assert_eq!(r.windows.len(), 2);
        assert_eq!(r.windows[1].percent, 100.0);
        assert_eq!(r.windows[1].resets_at, Some(1_765_000_000_000));
    }

    #[test]
    fn a_window_tells_when_it_starts_over_while_ahead() {
        let w = Window {
            id: "fiveHour".into(),
            label: None,
            percent: 0.0,
            resets_at: Some(1_765_000_000_000),
            exceeded: false,
        };
        assert!(reset_at(&w, 1_764_999_000_000).is_some());
        assert!(reset_at(&w, 1_765_000_000_000).is_none());
        assert!(
            reset_at(
                &Window {
                    resets_at: None,
                    ..w
                },
                0
            )
            .is_none()
        );
    }

    #[test]
    fn a_window_that_started_again_is_shown_unused() {
        let r = Report {
            name: "Claude".into(),
            windows: vec![
                Window {
                    id: "fiveHour".into(),
                    label: None,
                    percent: 90.0,
                    resets_at: Some(1_000),
                    exceeded: true,
                },
                Window {
                    id: "weekly".into(),
                    label: None,
                    percent: 40.0,
                    resets_at: Some(9_000),
                    exceeded: false,
                },
            ],
        };
        let now = r.as_of(5_000);
        assert_eq!(
            (now.windows[0].percent, now.windows[0].exceeded),
            (0.0, false)
        );
        assert_eq!(now.windows[1].percent, 40.0);
    }
}
