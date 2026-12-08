//! `/goal`: a standing goal the model keeps working toward. `/goal <text>` sets it and starts the first run; when
//! the model ends its answer without saying the goal is done or blocked, the turn goes on with a short note that
//! sends it back to the goal, up to [`MAX_ITER`] times. `/goal pause`, `resume` and `stop` (or the client's
//! buttons, through `_codezal/session/goal`) hold it, take it up again and drop it; stopping the turn drops it too.
//!
//! The goal is kept in the session file, so it stands when the session is opened again; the next turn that ends
//! sends the model back to it. Clients hear of it in `session_info_update`'s `_meta.codezal.goal`.
//!
//! The instructions travel in user messages, not in the system prompt, so the cached prefix of the conversation
//! stays the same. The notes that send the model back start with [`GOAL_NOTE`], which marks them as the agent's
//! (see [`super::wake::is_news`]), not the person's.

use codezal_protocol::{RpcError, SessionUpdate};
use codezal_store::{Goal, Record};
use serde_json::{json, Value};
use std::sync::Arc;

use super::Session;
use crate::{Client, Engine};

/// How many times the model is sent back to a goal before it is dropped.
pub const MAX_ITER: u32 = 30;
const DONE: &str = "[GOAL_DONE]";
const BLOCKED: &str = "[GOAL_BLOCKED]";
/// How a note sending the model back to its goal starts.
pub(crate) const GOAL_NOTE: &str = "[Goal: sent by the agent, not the user. ";

/// What `/goal` asks for.
#[derive(Debug, PartialEq)]
pub enum Command {
    Set(String),
    Pause,
    Resume,
    Stop,
}

/// Reads `/goal [text | pause | resume | stop]`; `None` for any other message. The words are also taken in
/// Turkish, as the desktop window speaks it.
pub fn command(text: &str) -> Option<Result<Command, String>> {
    let arg = crate::commands::argument(text, "goal")?;
    Some(match arg.to_lowercase().as_str() {
        "" => Err("say what the goal is: /goal <what should be true when done>".into()),
        "stop" | "cancel" | "durdur" => Ok(Command::Stop),
        "pause" | "duraklat" => Ok(Command::Pause),
        "resume" | "continue" | "devam" => Ok(Command::Resume),
        _ => Ok(Command::Set(arg.to_owned())),
    })
}

/// How a goal ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Done,
    Blocked,
    MaxIter,
    Stopped,
}

impl End {
    fn name(self) -> &'static str {
        match self {
            End::Done => "done",
            End::Blocked => "blocked",
            End::MaxIter => "maxIter",
            End::Stopped => "stopped",
        }
    }
}

/// What the model's answer says of the goal: done when `[GOAL_DONE]` stands alone on a line, blocked when a line
/// starts with `[GOAL_BLOCKED]`. Mentioning the words inside a sentence says neither.
pub fn said(answer: &str) -> Option<End> {
    let lines = || answer.lines().map(str::trim);
    if lines().any(|l| l == DONE) {
        Some(End::Done)
    } else if lines().any(|l| l.starts_with(BLOCKED)) {
        Some(End::Blocked)
    } else {
        None
    }
}

fn directive(g: &Goal) -> String {
    format!(
        "## ACTIVE GOAL\nUser-defined persistent goal: {}\nIteration: {}/{}\n\nWork toward this goal on your \
         own, step by step. When you end your answer without finishing, you will be sent back to it with \
         \"Continue.\" When the goal is fully reached and checked, end your answer with {DONE} on a line of its \
         own. If you cannot go on without the user (a decision, access, information only they have), end with \
         {BLOCKED} at the start of a line followed by what you need. Do not write either marker otherwise.",
        g.text,
        g.iter + 1,
        g.max_iter
    )
}

/// The message `/goal <text>` stands for: the person's goal, then how to work toward it.
fn kickoff(g: &Goal) -> String {
    format!(
        "{}\n\nA persistent goal was set. Start working toward it now.\n\n{}",
        g.text,
        directive(g)
    )
}

/// The note that sends the model back to the goal.
fn nudge(g: &Goal) -> String {
    format!("{GOAL_NOTE}]\n{}\n\nContinue.", directive(g))
}

/// What clients are told of the goal, as `_meta` of a `session_info_update`.
fn meta(goal: Option<&Goal>, ended: Option<End>) -> Value {
    match ended {
        Some(e) => json!({ "codezal": { "goal": goal, "goalEnded": e.name() } }),
        None => json!({ "codezal": { "goal": goal } }),
    }
}

impl Session {
    /// The update that tells a client the session's goal, for one that opens it; none without a goal.
    pub async fn goal_update(&self) -> Option<SessionUpdate> {
        let goal = self.state.lock().await.goal.clone()?;
        Some(SessionUpdate::SessionInfoUpdate {
            title: None,
            updated_at: None,
            meta: Some(meta(Some(&goal), None)),
        })
    }

    /// Changes the goal, writes it to the session file and tells the client.
    async fn put_goal(
        &self,
        eng: &Engine,
        client: &Arc<dyn Client>,
        goal: Option<Goal>,
        ended: Option<End>,
    ) {
        self.state.lock().await.goal = goal.clone();
        if let Err(e) = eng
            .store
            .append(&self.id, &[Record::Goal { goal: goal.clone() }])
        {
            tracing::error!("session {}: cannot write its goal: {e:#}", self.id);
        }
        self.notify(
            client,
            SessionUpdate::SessionInfoUpdate {
                title: None,
                updated_at: None,
                meta: Some(meta(goal.as_ref(), ended)),
            },
        );
    }

    /// Runs a `/goal` command: what the turn sends the model, or `None` when it needs no model call (pause,
    /// stop).
    pub(super) async fn goal_command(
        &self,
        eng: &Engine,
        client: &Arc<dyn Client>,
        cmd: Command,
    ) -> Result<Option<String>, RpcError> {
        match cmd {
            Command::Set(text) => {
                let g = Goal {
                    text,
                    iter: 0,
                    max_iter: MAX_ITER,
                    paused: false,
                };
                let first = kickoff(&g);
                self.put_goal(eng, client, Some(g), None).await;
                Ok(Some(first))
            }
            Command::Resume => {
                let mut g = self.standing_goal().await?;
                g.paused = false;
                let next = nudge(&g);
                self.put_goal(eng, client, Some(g), None).await;
                Ok(Some(next))
            }
            other => {
                self.goal_action(eng, client, other).await?;
                Ok(None)
            }
        }
    }

    async fn standing_goal(&self) -> Result<Goal, RpcError> {
        self.state
            .lock()
            .await
            .goal
            .clone()
            .ok_or_else(|| RpcError::invalid_params("this session has no goal"))
    }

    /// Pauses, resumes or stops the goal without a turn of its own (`_codezal/session/goal`). Resuming while no
    /// turn runs only lifts the pause: the next turn that ends goes back to the goal.
    pub async fn goal_action(
        &self,
        eng: &Engine,
        client: &Arc<dyn Client>,
        cmd: Command,
    ) -> Result<(), RpcError> {
        let mut g = self.standing_goal().await?;
        match cmd {
            Command::Pause => g.paused = true,
            Command::Resume => g.paused = false,
            Command::Stop => {
                self.put_goal(eng, client, None, Some(End::Stopped)).await;
                return Ok(());
            }
            Command::Set(_) => {
                return Err(RpcError::invalid_params("set a goal with /goal <text>"))
            }
        }
        self.put_goal(eng, client, Some(g), None).await;
        Ok(())
    }

    /// At the end of the model's answer: the note that sends it back to its goal, or `None` when there is no goal
    /// to go on with, ending the goal when the answer says it is done or blocked or it ran out of tries.
    pub(super) async fn goal_next(
        &self,
        eng: &Engine,
        client: &Arc<dyn Client>,
        answer: &str,
    ) -> Option<String> {
        let mut g = self.state.lock().await.goal.clone()?;
        if g.paused {
            return None;
        }
        let end = said(answer).or((g.iter + 1 >= g.max_iter).then_some(End::MaxIter));
        if let Some(end) = end {
            self.put_goal(eng, client, None, Some(end)).await;
            return None;
        }
        g.iter += 1;
        let next = nudge(&g);
        self.put_goal(eng, client, Some(g), None).await;
        Some(next)
    }

    /// The person stopped the turn: the goal goes with it, as they stopped the agent on purpose.
    pub(super) async fn goal_stopped(&self, eng: &Engine, client: &Arc<dyn Client>) {
        if self.state.lock().await.goal.is_some() {
            self.put_goal(eng, client, None, Some(End::Stopped)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_reads_its_word_or_takes_the_rest_as_the_goal() {
        assert_eq!(command("/goal stop"), Some(Ok(Command::Stop)));
        assert_eq!(command("/goal Duraklat"), Some(Ok(Command::Pause)));
        assert_eq!(command("/goal devam"), Some(Ok(Command::Resume)));
        assert_eq!(
            command("/goal  all tests pass "),
            Some(Ok(Command::Set("all tests pass".into())))
        );
        assert!(matches!(command("/goal"), Some(Err(_))));
        assert_eq!(command("/goals x"), None);
        assert_eq!(command("goal x"), None);
    }

    #[test]
    fn only_a_marker_on_its_own_line_ends_the_goal() {
        assert_eq!(said("Done.\n[GOAL_DONE]"), Some(End::Done));
        assert_eq!(said("  [GOAL_DONE]  "), Some(End::Done));
        assert_eq!(said("[GOAL_BLOCKED] need a key"), Some(End::Blocked));
        assert_eq!(said("End with [GOAL_DONE] when done."), None);
        assert_eq!(said("Learn to write [GOAL_BLOCKED]."), None);
        assert_eq!(said("Working on it."), None);
    }

    #[test]
    fn the_notes_tell_the_iteration_and_are_the_agents() {
        let g = Goal {
            text: "tests pass".into(),
            iter: 2,
            max_iter: 30,
            paused: false,
        };
        let n = nudge(&g);
        assert!(n.starts_with(GOAL_NOTE) && n.ends_with("Continue."));
        assert!(n.contains("Iteration: 3/30") && n.contains("tests pass"));
        assert!(super::super::wake::is_news(&n));
        assert!(kickoff(&g).starts_with("tests pass\n"));
        assert!(!super::super::wake::is_news(&kickoff(&g)));
    }
}
