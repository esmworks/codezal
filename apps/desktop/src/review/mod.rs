//! Shadow reviews: when the setting is on and a turn of Codezal's agent ends having changed files, the agent is
//! asked to have them reviewed out of sight (`_codezal/session/review`). The findings come as a card above the
//! composer, each to be marked real or a false positive; a chat opened again gets its last review back
//! (`_codezal/session/reviews`). Other agents have no such review.

use std::collections::{HashMap, HashSet};

use codezal_protocol::{SessionUpdate, ToolKind};
use rune::{El, Tx, col, el, icon, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::host::Host;
use crate::icons;
use crate::settings::view::{button, style};

pub mod words;

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub id: String,
    pub class: String,
    pub title: String,
    pub description: String,
    pub file: String,
    pub line: Option<u64>,
    pub evidence: String,
    pub verdict: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub id: String,
    pub files: Vec<String>,
    pub findings: Vec<Finding>,
}

#[derive(Default)]
pub struct State {
    /// Each chat's last review.
    pub reviews: HashMap<String, Review>,
    /// Chats being reviewed now.
    pub running: HashSet<String>,
    /// Chats whose turn changed files since their last message, to review when it ends.
    pub edited: HashSet<String>,
    /// Chats whose last review was asked for since they were opened.
    pub asked: HashSet<String>,
    /// Why the last review of a chat failed, until the card is put away.
    pub failed: HashMap<String, String>,
    /// Reviews put away; a new review shows again.
    pub hidden: HashSet<String>,
    /// The card shows its findings, not only their count.
    pub open: bool,
}

fn ours(s: &Host, session: &str) -> bool {
    s.pool.agent_of(session).is_none()
}

/// Notes a call that changes files in a turn of Codezal's agent.
pub fn told(s: &mut Host, session: &str, update: &SessionUpdate) {
    if let SessionUpdate::ToolCall(t) = update
        && t.kind == Some(ToolKind::Edit)
        && ours(s, session)
    {
        s.review.edited.insert(session.to_owned());
    }
}

/// A chat was opened, its history replayed: what the replay showed was changed in earlier turns, and its last
/// review is asked for once.
pub fn opened(s: &mut Host, session: &str) {
    s.review.edited.remove(session);
    if ours(s, session) && s.review.asked.insert(session.to_owned()) {
        s.ask(Ask::Reviews {
            session: session.to_owned(),
        });
    }
}

/// A message goes into a chat: what changes now is its turn's.
pub fn sending(s: &mut Host, session: &str) {
    s.review.edited.remove(session);
}

/// A turn ended: one that finished having changed files is reviewed, when the setting is on.
pub fn ended(s: &mut Host, session: &str, done: bool) {
    let changed = s.review.edited.remove(session);
    if !done || !changed || !s.settings.prefs.shadow_review || !ours(s, session) {
        return;
    }
    if s.review.running.insert(session.to_owned()) {
        s.review.failed.remove(session);
        s.ask(Ask::Review {
            session: session.to_owned(),
        });
    }
}

/// The agent's answer: `fresh` for a review just made, otherwise the last one kept.
pub fn taken(s: &mut Host, session: String, fresh: bool, result: Result<Value, String>) {
    if fresh {
        s.review.running.remove(&session);
    }
    match result {
        Ok(v) => {
            if let Some(r) = v.get("review").and_then(read) {
                if fresh {
                    // A review with findings opens; one that found nothing says so in a line.
                    s.review.open = !r.findings.is_empty();
                }
                s.review.reviews.insert(session, r);
            }
        }
        Err(e) if fresh => {
            s.review.failed.insert(session, e);
        }
        Err(_) => {}
    }
}

fn read(v: &Value) -> Option<Review> {
    let text = |f: &Value, k: &str| f.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let findings = v
        .get("findings")?
        .as_array()?
        .iter()
        .map(|f| Finding {
            id: text(f, "id"),
            class: text(f, "class"),
            title: text(f, "title"),
            description: text(f, "description"),
            file: text(f, "file"),
            line: f.get("line").and_then(Value::as_u64),
            evidence: text(f, "evidence"),
            verdict: f.get("verdict").and_then(Value::as_str).map(str::to_owned),
        })
        .collect();
    Some(Review {
        id: v.get("id")?.as_str()?.to_owned(),
        files: v
            .get("files")
            .and_then(Value::as_array)
            .map(|f| {
                f.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        findings,
    })
}

fn judge(s: &mut Host, session: &str, finding: &str, verdict: &str) {
    if let Some(f) = s
        .review
        .reviews
        .get_mut(session)
        .and_then(|r| r.findings.iter_mut().find(|f| f.id == finding))
    {
        f.verdict = Some(verdict.to_owned());
    }
    s.ask(Ask::Verdict {
        session: session.to_owned(),
        finding: finding.to_owned(),
        verdict: verdict.to_owned(),
    });
}

fn put_away(s: &mut Host, session: &str) {
    s.review.failed.remove(session);
    if let Some(r) = s.review.reviews.get(session) {
        let id = r.id.clone();
        s.review.hidden.insert(id);
    }
}

/// The card above the composer of the chat shown: the review running, its findings, or why it failed.
pub fn card(s: &Host, p: &Pal) -> Option<El> {
    if s.foreign() {
        return None;
    }
    let session = s.session.clone()?;
    let running = s.review.running.contains(&session);
    let failed = s.review.failed.get(&session);
    let review = s
        .review
        .reviews
        .get(&session)
        .filter(|r| !s.review.hidden.contains(&r.id));
    let (line, more) = if running {
        (words::running().to_owned(), false)
    } else if let Some(e) = failed {
        (words::failed(e), false)
    } else {
        let r = review?;
        let open = verdicts_open(r);
        (
            words::found(r.findings.len(), open, r.files.len()),
            !r.findings.is_empty(),
        )
    };
    let open = more && s.review.open;
    let toggle = more.then(|| {
        let (glyph, label) = if open {
            (&icons::COLLAPSE, words::hide())
        } else {
            (&icons::EXPAND, words::show())
        };
        crate::side::head_button(p, "review-toggle", glyph, label).on_press_tx(
            |s: &mut Host, tx: &mut Tx| {
                s.review.open = !s.review.open;
                tx.instant();
            },
        )
    });
    let sid = session.clone();
    let close = (!running).then(|| {
        crate::side::head_button(p, "review-close", &icons::X, crate::words::close()).on_press_tx(
            move |s: &mut Host, tx: &mut Tx| {
                put_away(s, &sid);
                tx.instant();
            },
        )
    });
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(&icons::SHIELD_CHECK, 14.0).color(p.muted))
        .child(
            text(line)
                .font(style(12.5, 500.0))
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(toggle)
        .children(close);
    let mut card = col()
        .key("review")
        .w_full()
        .px(12.0)
        .py(7.0)
        .gap(8.0)
        .radius(10.0)
        .fill(p.layer2)
        .border(1.0, p.border_muted)
        .child(head);
    if open && let Some(r) = review {
        let items: Vec<El> = r.findings.iter().map(|f| finding(p, &session, f)).collect();
        card = card.child(
            el().key("review-scroll")
                .w_full()
                .max_h(280.0)
                .scroll(rune::ScrollSpec::default())
                .child(
                    col()
                        .w_full()
                        .self_start()
                        .gap(10.0)
                        .pb(4.0)
                        .children(items),
                ),
        );
    }
    Some(
        row()
            .key("review-dock")
            .w_full()
            .px(37.0)
            .pb(6.0)
            .child(card),
    )
}

/// The findings not yet marked real or false.
fn verdicts_open(r: &Review) -> usize {
    r.findings.iter().filter(|f| f.verdict.is_none()).count()
}

fn finding(p: &Pal, session: &str, f: &Finding) -> El {
    let color = match f.class.as_str() {
        "bug" => p.danger,
        "risk" => p.warning,
        _ => p.muted,
    };
    let place = match f.line {
        Some(l) if !f.file.is_empty() => format!("{}:{l}", f.file),
        _ => f.file.clone(),
    };
    let title = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(words::class(&f.class).to_owned())
                .font(style(11.0, 600.0))
                .color(color),
        )
        .child(
            text(f.title.clone())
                .font(style(12.5, 500.0))
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            text(place)
                .font(style(11.5, 400.0))
                .color(p.faint)
                .truncate(),
        );
    let mut c = col()
        .key(format!("review-finding-{}", f.id))
        .w_full()
        .gap(4.0)
        .pt(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted)
        .child(title);
    if !f.description.is_empty() {
        c = c.child(
            text(f.description.clone())
                .font(style(12.0, 400.0))
                .color(p.muted)
                .wrap(),
        );
    }
    if !f.evidence.is_empty() {
        c = c.child(
            text(f.evidence.clone())
                .font(style(11.5, 400.0).mono())
                .color(p.faint)
                .wrap(),
        );
    }
    let foot = match f.verdict.as_deref() {
        Some(v) => row().child(
            text(words::marked(v).to_owned())
                .font(style(11.5, 400.0))
                .color(p.faint),
        ),
        None => {
            let (s1, s2) = (session.to_owned(), session.to_owned());
            let (f1, f2) = (f.id.clone(), f.id.clone());
            row()
                .gap(6.0)
                .child(
                    button(p, &format!("review-real-{}", f.id), words::real()).on_press_tx(
                        move |s: &mut Host, tx: &mut Tx| {
                            judge(s, &s1, &f1, "real");
                            tx.instant();
                        },
                    ),
                )
                .child(
                    button(
                        p,
                        &format!("review-false-{}", f.id),
                        words::false_positive(),
                    )
                    .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                        judge(s, &s2, &f2, "falsePositive");
                        tx.instant();
                    }),
                )
        }
    };
    c.child(foot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codezal_protocol::ToolCall;
    use serde_json::json;

    fn edit() -> SessionUpdate {
        SessionUpdate::ToolCall(
            serde_json::from_value::<ToolCall>(
                json!({"toolCallId": "e1", "title": "Edit a.rs", "kind": "edit"}),
            )
            .unwrap(),
        )
    }

    #[test]
    fn a_turn_that_changed_files_is_reviewed_once_it_ends_and_only_when_asked_to() {
        let mut s = Host::for_test("/tmp");
        s.settings.prefs.shadow_review = true;
        told(&mut s, "z1", &edit());
        ended(&mut s, "z1", false);
        assert!(
            s.review.running.is_empty(),
            "a stopped turn is not reviewed"
        );
        told(&mut s, "z1", &edit());
        ended(&mut s, "z1", true);
        assert!(s.review.running.contains("z1"));
        // A turn that changed nothing is not reviewed again.
        s.review.running.clear();
        ended(&mut s, "z1", true);
        assert!(s.review.running.is_empty());
        // Nor is one when the setting is off.
        s.settings.prefs.shadow_review = false;
        told(&mut s, "z1", &edit());
        ended(&mut s, "z1", true);
        assert!(s.review.running.is_empty());
        // Another agent's chat is not.
        s.settings.prefs.shadow_review = true;
        s.pool.sessions.insert("c1".into(), "claude".into());
        told(&mut s, "c1", &edit());
        ended(&mut s, "c1", true);
        assert!(s.review.running.is_empty());
    }

    #[test]
    fn findings_come_from_the_answer_and_a_verdict_marks_one() {
        let mut s = Host::for_test("/tmp");
        s.review.running.insert("z1".into());
        let review = json!({"review": {"id": "r1", "at": 1, "files": ["a.rs"], "findings": [
            {"id": "f1", "class": "bug", "title": "Off by one", "file": "a.rs", "line": 3},
            {"id": "f2", "class": "nit", "title": "Name", "verdict": "real"}
        ]}});
        taken(&mut s, "z1".into(), true, Ok(review));
        assert!(s.review.running.is_empty() && s.review.open);
        let r = &s.review.reviews["z1"];
        assert_eq!((r.findings[0].line, verdicts_open(r)), (Some(3), 1));
        judge(&mut s, "z1", "f1", "falsePositive");
        assert_eq!(
            s.review.reviews["z1"].findings[0].verdict.as_deref(),
            Some("falsePositive")
        );
        taken(&mut s, "z2".into(), true, Ok(json!({"review": null})));
        assert!(!s.review.reviews.contains_key("z2"));
        s.review.running.insert("z3".into());
        taken(&mut s, "z3".into(), true, Err("no model".into()));
        assert!(s.review.running.is_empty() && s.review.failed.contains_key("z3"));
    }
}
