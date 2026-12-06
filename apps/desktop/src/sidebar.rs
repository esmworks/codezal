//! The column on the left: the folder the agent works in, a new conversation, and the conversations kept for that
//! folder, newest first, so going back to one is a single press.

use rune::{El, FileDialogOptions, ScrollSpec, TextStyle, Tx, col, el, row, text};
use session_view::dock::{Variant, button};
use serde_json::Value;
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::host::Host;

pub const WIDTH: f32 = 264.0;

/// How many of a folder's conversations show before the rest is asked for: enough for the last few days' work,
/// few enough that the list reads at a glance.
const NEWEST: usize = 30;

/// A conversation as the list shows it.
#[derive(Debug, PartialEq)]
struct Row<'a> {
    id: &'a str,
    title: &'a str,
    group: &'static str,
}

/// The group a day falls in, counted back from today, as the terminal UI groups its session list.
fn day_group(days_ago: i64) -> &'static str {
    match days_ago {
        i64::MIN..=0 => "Today",
        1 => "Yesterday",
        2..=6 => "This week",
        _ => "Earlier",
    }
}

/// The folder's conversations worth going back to, most recently changed first as the agent lists them. One that
/// never got a message has no title and nothing in it, so it is left out unless it is the open one.
fn listed<'a>(
    sessions: &'a [Value],
    cwd: &str,
    open: Option<&str>,
    today: chrono::NaiveDate,
) -> Vec<Row<'a>> {
    sessions
        .iter()
        .filter(|v| v["cwd"].as_str() == Some(cwd))
        .filter_map(|v| {
            let id = v["sessionId"].as_str()?;
            let title = v["title"].as_str().filter(|t| !t.trim().is_empty());
            if title.is_none() && open != Some(id) {
                return None;
            }
            let day = v["updatedAt"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.with_timezone(&chrono::Local).date_naive());
            Some(Row {
                id,
                title: title.unwrap_or("Untitled"),
                group: day.map_or("Earlier", |d| day_group((today - d).num_days())),
            })
        })
        .collect()
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

/// The last part of a folder's path, which is how people name their projects.
fn folder_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(path)
}

pub fn view(s: &Host, p: &Pal) -> El {
    let folder = row()
        .key("folder")
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(8.0)
        .radius(10.0)
        .center_y()
        .hover(p.layer2)
        .child(
            text(folder_name(&s.cwd).to_owned())
                .font(style(14.0, 600.0))
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .on_press_tx(|_s: &mut Host, tx: &mut Tx| {
            tx.open_folder(
                FileDialogOptions::new(),
                |s: &mut Host, picked, tx: &mut Tx| {
                    if let Ok(Some(dir)) = picked {
                        s.new_session();
                        s.cwd = dir.display().to_string();
                        s.all_sessions = false;
                        tx.instant();
                    }
                },
            );
        });
    let new = button(
        p,
        "new-session",
        "New conversation",
        Variant::Neutral,
        None,
        true,
    )
    .on_press_tx(|s: &mut Host, tx: &mut Tx| {
        s.new_session();
        s.ask(Ask::List);
        tx.focus("composer", false);
        tx.instant();
    });
    let mut list = col().key("sessions").w_full().gap(2.0);
    let today = chrono::Local::now().date_naive();
    let rows = listed(&s.sessions, &s.cwd, s.session.as_deref(), today);
    if rows.is_empty() {
        list = list.child(
            text("No conversations in this folder yet.".to_owned())
                .font(style(13.0, 400.0))
                .color(p.faint)
                .px(10.0)
                .pt(8.0),
        );
    }
    // The open one always shows, wherever it falls.
    let open_at = rows.iter().position(|r| s.session.as_deref() == Some(r.id));
    let shown = if s.all_sessions || open_at.is_some_and(|i| i >= NEWEST) {
        rows.len()
    } else {
        rows.len().min(NEWEST)
    };
    let mut group = "";
    for r in &rows[..shown] {
        if r.group != group {
            group = r.group;
            list = list.child(
                text(group.to_owned())
                    .font(style(12.0, 500.0))
                    .color(p.faint)
                    .px(10.0)
                    .pt(10.0)
                    .pb(2.0),
            );
        }
        let id = r.id.to_owned();
        let open = s.session.as_deref() == Some(r.id);
        let cwd = s.cwd.clone();
        list = list.child(
            el().key(format!("session-{id}"))
                .w_full()
                .h(32.0)
                .px(10.0)
                .radius(8.0)
                .center_y()
                .fill(if open {
                    p.layer3
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover(p.layer2)
                .child(
                    text(r.title.to_owned())
                        .font(style(13.0, if open { 600.0 } else { 400.0 }))
                        .color(if open { p.text } else { p.muted })
                        .truncate(),
                )
                .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                    if s.session.as_deref() != Some(id.as_str()) {
                        s.open_session(&id, &cwd);
                    }
                    tx.instant();
                }),
        );
    }
    if shown < rows.len() {
        list = list.child(
            el().key("more-sessions")
                .w_full()
                .h(32.0)
                .px(10.0)
                .radius(8.0)
                .center_y()
                .hover(p.layer2)
                .child(
                    text(format!("Show {} older", rows.len() - shown))
                        .font(style(13.0, 400.0))
                        .color(p.faint),
                )
                .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                    s.all_sessions = true;
                    tx.instant();
                }),
        );
    }
    let mut column = col()
        .key("sidebar")
        .w(WIDTH)
        .h_full()
        .fill(p.bg_deep)
        .border(1.0, p.border_muted)
        .px(10.0)
        .pt(44.0)
        .pb(10.0)
        .gap(8.0)
        .child(folder)
        .child(new)
        .child(
            el().key("sessions-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        );
    if let Some(status) = &s.status {
        column = column.child(
            text(status.clone())
                .font(style(12.0, 400.0))
                .color(p.faint)
                .px(10.0),
        );
    }
    column
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    fn session(id: &str, title: Option<&str>, at: &str) -> serde_json::Value {
        json!({"sessionId": id, "cwd": "/w", "title": title, "updatedAt": at})
    }

    #[test]
    fn empty_conversations_are_left_out_and_the_rest_grouped_by_day() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let noon = |m: u32, d: u32| {
            chrono::NaiveDate::from_ymd_opt(2026, m, d)
                .unwrap()
                .and_hms_opt(12, 0, 0)
                .unwrap()
                .and_local_timezone(chrono::Local)
                .unwrap()
                .to_rfc3339()
        };
        let list = vec![
            session("a", Some("Fix the build"), &noon(12, 6)),
            session("b", None, &noon(12, 6)),
            session("c", Some("Release"), &noon(12, 5)),
            session("d", Some("Plan"), &noon(12, 2)),
            session("e", Some("Old"), &noon(11, 20)),
            json!({"sessionId": "f", "cwd": "/elsewhere", "title": "Other folder"}),
        ];
        let rows = super::listed(&list, "/w", None, today);
        let got: Vec<_> = rows.iter().map(|r| (r.id, r.group)).collect();
        assert_eq!(
            got,
            [
                ("a", "Today"),
                ("c", "Yesterday"),
                ("d", "This week"),
                ("e", "Earlier")
            ]
        );
        // The open one shows even before its first message.
        let rows = super::listed(&list, "/w", Some("b"), today);
        assert_eq!(rows[1].title, "Untitled");
    }

    #[test]
    fn a_folder_is_named_by_its_last_part() {
        assert_eq!(super::folder_name("/Users/me/code/app/"), "app");
        assert_eq!(super::folder_name("/"), "/");
    }
}
