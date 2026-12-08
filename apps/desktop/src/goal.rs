//! A chat's standing goal (`/goal`): the strip above the composer with its text, how far it got and buttons to
//! pause, resume and stop it, and the line the timeline gets when it ends. Codezal's agent tells the goal in
//! `session_info_update`'s `_meta.codezal.goal`; other agents have none.

use std::collections::HashMap;

use codezal_protocol::SessionUpdate;
use opencode_kit::model::NoticeKind;
use rune::{El, Tx, col, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::host::Host;
use crate::settings::view::{button, style};

/// How the agent's note sending the model back to its goal starts.
const NOTE: &str = "[Goal: sent by the agent, not the user. ";
/// What follows the goal's text in the message `/goal <text>` stands for.
const KICKOFF: &str =
    "\n\nA persistent goal was set. Start working toward it now.\n\n## ACTIVE GOAL";

#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    pub text: String,
    pub iter: u64,
    pub max: u64,
    pub paused: bool,
}

#[derive(Default)]
pub struct State {
    /// The goals standing, by session.
    pub goals: HashMap<String, Goal>,
}

/// Takes in what an update says of a session's goal.
pub fn told(s: &mut Host, session: &str, update: &SessionUpdate) {
    let SessionUpdate::SessionInfoUpdate { meta: Some(m), .. } = update else {
        return;
    };
    let Some(codezal) = m.get("codezal") else {
        return;
    };
    let Some(goal) = codezal.get("goal") else {
        return;
    };
    match read(goal) {
        Some(g) => {
            s.goal.goals.insert(session.to_owned(), g);
        }
        None => {
            s.goal.goals.remove(session);
        }
    }
    let ended = codezal.get("goalEnded").and_then(Value::as_str);
    if let Some(how) = ended
        && s.session.as_deref() == Some(session)
    {
        s.fold
            .marker(NoticeKind::Text(crate::words::goal_ended(how).to_owned()));
    }
}

fn read(v: &Value) -> Option<Goal> {
    Some(Goal {
        text: v.get("text")?.as_str()?.to_owned(),
        iter: v.get("iter").and_then(Value::as_u64).unwrap_or(0),
        max: v.get("maxIter").and_then(Value::as_u64).unwrap_or(30),
        paused: v.get("paused").and_then(Value::as_bool) == Some(true),
    })
}

/// The short line shown for the agent's note that sent the model back to its goal; `None` for other news.
pub fn note_line(text: &str) -> Option<String> {
    if !text.starts_with(NOTE) {
        return None;
    }
    let step = text
        .lines()
        .find_map(|l| l.strip_prefix("Iteration: "))
        .unwrap_or("")
        .trim();
    Some(crate::words::goal_went_on(step))
}

/// The person's words for the message `/goal <text>` stands for, as they typed them; `None` for another message.
pub fn typed(text: &str) -> Option<String> {
    let (goal, _) = text.split_once(KICKOFF)?;
    Some(format!("/goal {goal}"))
}

/// The strip above the composer of the chat shown, while it has a goal.
pub fn strip(s: &Host, p: &Pal) -> Option<El> {
    if s.foreign() {
        return None;
    }
    let session = s.session.clone()?;
    let g = s.goal.goals.get(&session)?;
    let paused = g.paused;
    let state = if paused {
        crate::words::goal_paused()
    } else {
        crate::words::goal_running()
    };
    let shown = (g.iter + 1).min(g.max);
    let (sid, sid2) = (session.clone(), session);
    let toggle = if paused {
        button(p, "goal-resume", crate::words::goal_resume()).on_press_tx(
            move |s: &mut Host, tx: &mut Tx| {
                resume(s, &sid);
                tx.instant();
            },
        )
    } else {
        button(p, "goal-pause", crate::words::goal_pause()).on_press_tx(
            move |s: &mut Host, tx: &mut Tx| {
                act(s, &sid, "pause");
                tx.instant();
            },
        )
    };
    let stop = button(p, "goal-stop", crate::words::goal_stop()).on_press_tx(
        move |s: &mut Host, tx: &mut Tx| {
            act(s, &sid2, "stop");
            tx.instant();
        },
    );
    Some(
        row().key("goal-dock").w_full().px(37.0).pb(6.0).child(
            row()
                .key("goal")
                .w_full()
                .px(12.0)
                .py(7.0)
                .gap(10.0)
                .center_y()
                .radius(10.0)
                .fill(p.layer2)
                .border(1.0, p.border_muted)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(g.text.clone())
                                .font(style(12.5, 500.0))
                                .color(p.text)
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{state} · {}",
                                crate::words::goal_step(shown, g.max)
                            ))
                            .font(style(11.5, 400.0))
                            .color(p.muted),
                        ),
                )
                .child(toggle)
                .child(stop),
        ),
    )
}

fn act(s: &mut Host, session: &str, action: &str) {
    s.ask(Ask::Goal {
        session: session.to_owned(),
        action: action.to_owned(),
    });
}

/// Taking the goal up again: while a turn runs the pause is only lifted, and its end goes back to the goal; with
/// none running, a turn starts toward it.
fn resume(s: &mut Host, session: &str) {
    if s.live {
        act(s, session, "resume");
    } else {
        s.send("/goal resume".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_agents_words_read_as_the_person_typed_them_and_its_notes_as_a_step() {
        assert_eq!(
            typed(
                "ship it\n\nA persistent goal was set. Start working toward it now.\n\n## ACTIVE GOAL\n…"
            ),
            Some("/goal ship it".into())
        );
        assert_eq!(typed("ship it"), None);
        let note = "[Goal: sent by the agent, not the user. ]\n## ACTIVE GOAL\nUser-defined persistent goal: x\nIteration: 3/30\n\nContinue.";
        assert!(note_line(note).unwrap().contains("3/30"));
        assert_eq!(note_line("[Background commands ended: x]"), None);
    }

    #[test]
    fn a_goal_comes_and_goes_with_the_agents_updates() {
        let mut s = Host::for_test("/tmp");
        let update = |goal: Value| SessionUpdate::SessionInfoUpdate {
            title: None,
            updated_at: None,
            meta: Some(json!({"codezal": goal})),
        };
        told(
            &mut s,
            "s1",
            &update(json!({"goal": {"text": "t", "iter": 2, "maxIter": 30, "paused": true}})),
        );
        let g = s.goal.goals.get("s1").unwrap();
        assert_eq!((g.iter, g.max, g.paused), (2, 30, true));
        told(&mut s, "s1", &update(json!({"other": 1})));
        assert!(s.goal.goals.contains_key("s1"));
        told(
            &mut s,
            "s1",
            &update(json!({"goal": null, "goalEnded": "done"})),
        );
        assert!(!s.goal.goals.contains_key("s1"));
    }
}
