//! Usage: what Codezal's agent used, from its ledger (`_codezal/usage`): today, this month and each of the last 7
//! or 30 days, and the month by model, with the estimated cost. A monthly budget kept here is checked when a turn
//! ends; reaching 80% of it and then all of it puts a card in the sidebar, once each for a month and a budget.

use rune::{El, TextEdit, Tx, col, el, row, text, text_input};
use serde_json::Value;
use session_view::palette::Pal;

use super::calls::Call;
use super::view::{button, line, note, section, style, value};
use crate::host::Host;

pub mod words;

/// Least time between two looks at the month for the budget, in milliseconds.
const LOOK_EVERY_MS: i64 = 60_000;
/// Warnings kept as given, the latest last; older ones are of months long gone.
const KEEP_WARNED: usize = 12;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sum {
    pub calls: u64,
    pub tokens: u64,
    pub usd: f64,
    pub unpriced: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub name: String,
    pub provider: Option<String>,
    pub sum: Sum,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub today: Sum,
    pub month: Sum,
    pub month_start: String,
    /// Each day, oldest first.
    pub days: Vec<(String, Sum)>,
    pub models: Vec<Model>,
}

/// A warning in the sidebar: the level reached (80 or 100), the month's cost and the budget.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    pub level: u8,
    pub usd: f64,
    pub budget: f64,
}

pub struct State {
    pub usage: Option<Usage>,
    pub loading: bool,
    pub error: Option<String>,
    /// The bars show 30 days, not 7.
    pub month_bars: bool,
    pub budget: TextEdit,
    pub budget_error: bool,
    pub warning: Option<Warning>,
    /// When the month was last asked for, for the budget.
    looked_ms: Option<i64>,
}

impl Default for State {
    fn default() -> Self {
        State {
            usage: None,
            loading: false,
            error: None,
            month_bars: false,
            budget: TextEdit::new(""),
            budget_error: false,
            warning: None,
            looked_ms: None,
        }
    }
}

fn at<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or(&Value::Null)
}

fn sum(v: &Value) -> Sum {
    let n = |k: &str| at(v, k).as_u64().unwrap_or(0);
    Sum {
        calls: n("calls"),
        tokens: n("input") + n("output") + n("cacheRead") + n("cacheWrite"),
        usd: at(v, "usd").as_f64().unwrap_or(0.0),
        unpriced: n("unpriced"),
    }
}

pub fn read(v: &Value) -> Usage {
    Usage {
        today: sum(at(v, "today")),
        month: sum(at(v, "month")),
        month_start: at(v, "monthStart").as_str().unwrap_or_default().to_owned(),
        days: at(v, "days")
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| {
                (
                    at(d, "date").as_str().unwrap_or_default().to_owned(),
                    sum(at(d, "sum")),
                )
            })
            .collect(),
        models: at(v, "models")
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                Some(Model {
                    name: at(m, "model").as_str()?.to_owned(),
                    provider: at(m, "provider").as_str().map(str::to_owned),
                    sum: sum(at(m, "sum")),
                })
            })
            .collect(),
    }
}

/// Dollars as the page writes them: cents, or "<$0.01" for less than a cent that is not nothing.
pub fn dollars(usd: f64) -> String {
    if usd > 0.0 && usd < 0.005 {
        "<$0.01".into()
    } else {
        format!("${usd:.2}")
    }
}

/// Tokens in thousands or millions.
pub fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", n as f64 / 1_000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

fn ask(s: &mut Host) {
    s.settings.usage.looked_ms = Some(s.now_ms);
    super::call(s, Call::Usage { days: 30 });
}

pub fn enter(s: &mut Host) {
    s.settings.usage.loading = true;
    let shown = s
        .settings
        .prefs
        .monthly_budget
        .map(|b| format!("{b}"))
        .unwrap_or_default();
    s.settings.usage.budget = TextEdit::new(shown);
    s.settings.usage.budget_error = false;
    ask(s);
}

/// A turn ended, or the agent came up: with a budget set, the month is looked at, not more than once a minute.
pub fn look(s: &mut Host) {
    if s.settings.prefs.monthly_budget.is_none() {
        return;
    }
    let due = s
        .settings
        .usage
        .looked_ms
        .is_none_or(|t| s.now_ms.saturating_sub(t) >= LOOK_EVERY_MS);
    if due {
        ask(s);
    }
}

pub fn taken(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.usage;
    st.loading = false;
    match r {
        Ok(v) => {
            st.usage = Some(read(&v));
            st.error = None;
            check(s);
        }
        Err(e) => st.error = Some(e),
    }
}

/// Puts up the warning for the level the month reached and keeps that it was given.
fn check(s: &mut Host) {
    if warn(s) {
        s.settings.save();
    }
}

/// Puts up the warning for the level the month reached, unless it was given for this month and budget before;
/// true when it did.
fn warn(s: &mut Host) -> bool {
    let Some(budget) = s.settings.prefs.monthly_budget else {
        return false;
    };
    let Some(u) = &s.settings.usage.usage else {
        return false;
    };
    let usd = u.month.usd;
    let level: u8 = if usd >= budget {
        100
    } else if usd >= budget * 0.8 {
        80
    } else {
        return false;
    };
    let key = format!("{}:{level}:{budget}", u.month_start);
    if s.settings.prefs.budget_warned.contains(&key) {
        return false;
    }
    s.settings.usage.warning = Some(Warning { level, usd, budget });
    let prefs = &mut s.settings.prefs;
    prefs.budget_warned.push(key);
    let extra = prefs.budget_warned.len().saturating_sub(KEEP_WARNED);
    prefs.budget_warned.drain(..extra);
    true
}

fn keep_budget(s: &mut Host, tx: &mut Tx) {
    let typed = s.settings.usage.budget.text.trim().replace(',', ".");
    let budget = if typed.is_empty() {
        None
    } else {
        match typed.parse::<f64>() {
            Ok(b) if b > 0.0 && b.is_finite() => Some(b),
            _ => {
                s.settings.usage.budget_error = true;
                tx.instant();
                return;
            }
        }
    };
    s.settings.usage.budget_error = false;
    super::set_prefs(s, tx, |prefs| prefs.monthly_budget = budget);
    check(s);
}

fn tile(p: &Pal, key: &str, label: &str, sm: &Sum) -> El {
    col()
        .key(key.to_owned())
        .grow(1.0)
        .min_w(0.0)
        .px(16.0)
        .py(12.0)
        .gap(3.0)
        .radius(12.0)
        .fill(p.layer1)
        .border(1.0, p.border)
        .child(
            text(label.to_owned())
                .font(style(12.0, 500.0))
                .color(p.muted),
        )
        .child(text(dollars(sm.usd)).font(style(20.0, 600.0)).color(p.text))
        .child(
            text(format!(
                "{} · {}",
                words::tokens(&count(sm.tokens)),
                words::calls(sm.calls)
            ))
            .font(style(12.0, 400.0))
            .color(p.faint)
            .truncate(),
        )
}

fn bars(s: &Host, p: &Pal, u: &Usage) -> El {
    let n = if s.settings.usage.month_bars { 30 } else { 7 };
    let days: Vec<&(String, Sum)> = u.days.iter().rev().take(n).rev().collect();
    // Bars measure cost; with no cost at all in the range, tokens.
    let by_cost = days.iter().any(|(_, d)| d.usd > 0.0);
    let measure = |d: &Sum| if by_cost { d.usd } else { d.tokens as f64 };
    let top = days.iter().map(|(_, d)| measure(d)).fold(0.0, f64::max);
    const H: f32 = 110.0;
    let columns = days.iter().enumerate().map(|(i, (date, d))| {
        let h = if top > 0.0 {
            ((measure(d) / top) as f32 * H).max(if d.calls > 0 { 2.0 } else { 0.0 })
        } else {
            0.0
        };
        let tip = format!(
            "{date}: {} · {} · {}",
            dollars(d.usd),
            words::tokens(&count(d.tokens)),
            words::calls(d.calls)
        );
        let label = if i == 0 || i + 1 == days.len() || (n == 30 && i % 7 == 0) {
            date.get(5..).unwrap_or(date).to_owned()
        } else {
            String::new()
        };
        col()
            .key(format!("usage-day-{date}"))
            .grow(1.0)
            .min_w(0.0)
            .gap(4.0)
            .help(tip.clone())
            .label(tip)
            .child(
                col()
                    .w_full()
                    .h(H)
                    .justify_end()
                    .child(el().w_full().h(h).radius(3.0).fill(p.accent)),
            )
            .child(
                text(label)
                    .font(style(10.5, 400.0))
                    .color(p.faint)
                    .truncate(),
            )
    });
    let range = |key: &str, label: String, month: bool| {
        let on = s.settings.usage.month_bars == month;
        let b = button(p, key, &label);
        let b = if on { b.fill(p.layer2) } else { b };
        b.on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            s.settings.usage.month_bars = month;
            tx.instant();
        })
    };
    col()
        .key("row-usage-bars")
        .w_full()
        .px(18.0)
        .py(14.0)
        .gap(12.0)
        .child(
            row()
                .gap(6.0)
                .child(range("usage-week", words::last(7), false))
                .child(range("usage-month", words::last(30), true)),
        )
        .child(
            row()
                .w_full()
                .gap(if n == 30 { 3.0 } else { 10.0 })
                .children(columns),
        )
}

fn model_row(p: &Pal, m: &Model) -> El {
    let mut about = vec![
        words::calls(m.sum.calls),
        words::tokens(&count(m.sum.tokens)),
    ];
    if let Some(provider) = &m.provider {
        about.insert(0, provider.clone());
    }
    let cost = if m.sum.unpriced == m.sum.calls && m.sum.calls > 0 {
        words::no_price().to_owned()
    } else {
        dollars(m.sum.usd)
    };
    line(
        p,
        &format!("usage-model-{}", m.name),
        &m.name,
        Some(&about.join(" · ")),
        value(p, cost),
    )
}

fn budget_row(s: &Host, p: &Pal) -> El {
    let st = &s.settings.usage;
    let input = text_input(&st.budget, style(13.0, 400.0))
        .key("usage-budget")
        .label(words::budget())
        .placeholder(words::budget_placeholder(), p.faint)
        .color(p.text)
        .on_edit(|s: &mut Host| &mut s.settings.usage.budget)
        .on_submit(keep_budget)
        .w(90.0)
        .padding(7.0)
        .radius(9.0)
        .fill(p.bg_base)
        .border(1.0, if st.budget_error { p.danger } else { p.border });
    let about = if st.budget_error {
        words::budget_bad()
    } else {
        words::budget_about()
    };
    line(
        p,
        "usage-budget",
        words::budget(),
        Some(about),
        row()
            .gap(8.0)
            .center_y()
            .child(input)
            .child(button(p, "usage-budget-save", super::words::save()).on_press_tx(keep_budget)),
    )
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let st = &s.settings.usage;
    let mut out = Vec::new();
    match &st.usage {
        None => out.push(note(
            p,
            if st.loading {
                super::words::loading()
            } else {
                words::nothing()
            },
        )),
        Some(u) => {
            let last30 = u.days.iter().fold(Sum::default(), |mut a, (_, d)| {
                a.calls += d.calls;
                a.tokens += d.tokens;
                a.usd += d.usd;
                a.unpriced += d.unpriced;
                a
            });
            out.push(
                row()
                    .key("usage-tiles")
                    .w_full()
                    .gap(10.0)
                    .child(tile(p, "usage-today", words::today(), &u.today))
                    .child(tile(p, "usage-this-month", words::month(), &u.month))
                    .child(tile(p, "usage-last-30", &words::last(30), &last30)),
            );
            out.push(section(
                p,
                "usage-daily",
                words::daily(),
                vec![bars(s, p, u)],
            ));
            if !u.models.is_empty() {
                let rows = u.models.iter().map(|m| model_row(p, m)).collect();
                out.push(section(p, "usage-models", words::by_model(), rows));
            }
            if u.month.unpriced > 0 {
                out.push(note(p, words::unpriced(u.month.unpriced)));
            }
        }
    }
    out.push(section(
        p,
        "usage-budget",
        words::budget(),
        vec![budget_row(s, p)],
    ));
    out.push(note(p, words::about()));
    if let Some(e) = &st.error {
        out.push(text(e.clone()).font(style(13.0, 400.0)).color(p.danger));
    }
    out
}

/// The sidebar's card while a budget warning stands.
pub fn card(s: &Host, p: &Pal) -> Option<El> {
    let w = s.settings.usage.warning.as_ref()?;
    let color = if w.level >= 100 { p.danger } else { p.warning };
    Some(
        col()
            .key("budget-warning")
            .w_full()
            .px(12.0)
            .py(10.0)
            .gap(6.0)
            .radius(10.0)
            .fill(p.layer2)
            .border(1.0, p.border_muted)
            .role("note")
            .child(
                text(words::warn_title(w.level).to_owned())
                    .font(style(13.0, 600.0))
                    .color(color),
            )
            .child(
                text(words::warn_body(&dollars(w.usd), &dollars(w.budget)))
                    .font(style(12.0, 400.0))
                    .color(p.muted)
                    .wrap()
                    .w_full(),
            )
            .child(
                row()
                    .gap(6.0)
                    .pt(2.0)
                    .child(button(p, "budget-see", words::see()).on_press_tx(
                        |s: &mut Host, tx: &mut Tx| {
                            s.settings.usage.warning = None;
                            super::open_at(s, super::Page::Usage, tx);
                        },
                    ))
                    .child(button(p, "budget-dismiss", words::dismiss()).on_press_tx(
                        |s: &mut Host, tx: &mut Tx| {
                            s.settings.usage.warning = None;
                            tx.instant();
                        },
                    )),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer(month_usd: f64) -> Value {
        json!({
            "today": {"calls": 2, "input": 1500, "output": 500, "cacheRead": 0, "cacheWrite": 0, "usd": 0.5, "unpriced": 1},
            "month": {"calls": 9, "input": 9000, "output": 1000, "cacheRead": 0, "cacheWrite": 0, "usd": month_usd, "unpriced": 1},
            "monthStart": "2026-12-01",
            "days": [{"date": "2026-12-07", "sum": {"calls": 0}}, {"date": "2026-12-08", "sum": {"calls": 2, "usd": 0.5}}],
            "models": [{"provider": "p", "model": "m", "sum": {"calls": 9, "usd": month_usd}}, {"model": "x"}]
        })
    }

    #[test]
    fn the_ledgers_sums_are_read_and_written_short() {
        let u = read(&answer(3.0));
        assert_eq!(
            (u.today.calls, u.today.tokens, u.today.unpriced),
            (2, 2000, 1)
        );
        assert_eq!(u.days.len(), 2);
        assert_eq!(u.models.len(), 2);
        assert_eq!(u.models[0].provider.as_deref(), Some("p"));
        assert_eq!(dollars(0.004), "<$0.01");
        assert_eq!(dollars(0.0), "$0.00");
        assert_eq!(dollars(12.345), "$12.35");
        assert_eq!(
            (count(999), count(1_500), count(2_500_000)),
            ("999".into(), "1.5K".into(), "2.5M".into())
        );
    }

    #[test]
    fn a_budget_warns_once_at_eighty_percent_and_once_when_reached() {
        // `warn`, not `check`: the test's settings are kept in memory only, as their path is the real one.
        let mut s = Host::for_test("/p");
        s.settings.prefs.monthly_budget = Some(10.0);
        let take = |s: &mut Host, usd: f64| {
            s.settings.usage.warning = None;
            s.settings.usage.usage = Some(read(&answer(usd)));
            let warned = warn(s);
            (s.settings.usage.warning.as_ref().map(|w| w.level), warned)
        };
        assert_eq!(take(&mut s, 7.0), (None, false));
        assert_eq!(take(&mut s, 8.5), (Some(80), true));
        assert_eq!(take(&mut s, 9.0), (None, false));
        assert_eq!(take(&mut s, 10.0), (Some(100), true));
        assert_eq!(take(&mut s, 12.0), (None, false));
        // A new budget warns again.
        s.settings.prefs.monthly_budget = Some(20.0);
        assert_eq!(take(&mut s, 16.0), (Some(80), true));
    }
}
