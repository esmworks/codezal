//! A new chat's own git worktree. The session the TUI opens at the start, and on `/new`, is in the folder itself,
//! so its models and modes can be shown before anything is typed; the first message moves the chat into a worktree
//! of its own, by opening a session there with the same model and mode, before it is sent. Any agent then works in
//! the worktree without knowing. `/worktree` tells where the chat stands, sets whether new chats get one, and
//! brings the work back, keeps the branch or throws it away.

use std::path::PathBuf;

use codezal_worktree::{Refused, Use};

use super::App;

/// What the TUI keeps about worktrees.
pub(crate) struct Worktrees {
    /// Codezal's folder, where the setting is kept.
    home: PathBuf,
    /// The setting: every new chat, each one as asked, or none.
    pub(super) setting: Use,
    /// Whether the next chat to get its first message moves into a worktree.
    pub(super) wanted: bool,
    /// The folder chats start in, which the TUI was started in.
    pub(super) project: String,
    /// The session open has had no message yet, so the first one may still move it.
    pub(super) fresh: bool,
}

impl Worktrees {
    /// For a TUI started in `cwd`. One started inside a chat's worktree works there: that folder was picked.
    pub(crate) fn new(home: PathBuf, cwd: &str) -> Worktrees {
        let setting = Use::load(&home);
        let inside = codezal_worktree::project_of(cwd) != cwd;
        Worktrees {
            home,
            setting,
            wanted: setting == Use::Always && !inside,
            // Its project is where chats go back to once that worktree is finished and gone.
            project: if inside {
                codezal_worktree::in_project(cwd)
            } else {
                cwd.to_owned()
            },
            fresh: false,
        }
    }

    /// Back to what the setting says, for a new chat.
    fn reset(&mut self) {
        self.wanted = match self.setting {
            Use::Always => true,
            // Asked each time: off until `/worktree on` says otherwise.
            Use::Ask | Use::Never => false,
        };
    }
}

/// The prompt that asks the agent to commit what it left uncommitted, so the work can be merged.
const COMMIT: &str =
    "Commit all the changes in this folder with a message that says what the work was. Do not \
merge, rebase or push.";

impl App {
    /// Sends the first message of a chat, moving it into a worktree first when it is to have one.
    pub(super) async fn prompt_first(&mut self, text: String) {
        // A chat already in a worktree, as after a switch of agent, stays in it.
        if self.worktrees.fresh && self.worktrees.wanted && self.cwd == self.worktrees.project {
            self.enter_worktree().await;
        }
        self.worktrees.fresh = false;
        self.send_prompt(text);
    }

    /// Makes the worktree and opens the chat's session there, closing the one opened in the folder. A folder that
    /// is not in a repository with a commit stays as it is without a word: there is nothing to keep apart.
    async fn enter_worktree(&mut self) {
        let project = PathBuf::from(&self.worktrees.project);
        let made = match tokio::task::spawn_blocking(move || codezal_worktree::make(&project)).await
        {
            Ok(Ok(made)) => made,
            Ok(Err(why)) => {
                if !why.contains("git repository") && !why.contains("commit to start from") {
                    self.info(format!("this chat works in the folder itself: {why}"));
                }
                return;
            }
            Err(_) => return,
        };
        let left = self.session.clone();
        let before = std::mem::replace(&mut self.cwd, made.dir.display().to_string());
        if !self.new_session().await {
            self.cwd = before;
            let dir = made.dir.clone();
            let _ = tokio::task::spawn_blocking(move || codezal_worktree::discard(&dir)).await;
            return;
        }
        if let Some(old) = left.filter(|old| Some(old) != self.session.as_ref()) {
            self.close_session(old);
        }
        self.branch = super::git_branch(&made.root);
        self.info(format!(
            "this chat works in its own worktree, {}, on branch {} from {}; /worktree merge brings the work back",
            made.root.display(),
            made.branch,
            made.base
        ));
        if made.uncommitted {
            self.info(format!(
                "the changes not committed in {} are not in the worktree",
                self.worktrees.project
            ));
        }
    }

    /// Leaves the chat's worktree for the folder the TUI started in, before another chat opens: one that changed
    /// nothing is removed, one with work is kept and said.
    pub(super) fn leave_worktree(&mut self) {
        self.worktrees.reset();
        if self.cwd == self.worktrees.project {
            return;
        }
        let dir = PathBuf::from(&self.cwd);
        self.cwd = self.worktrees.project.clone();
        self.branch = super::git_branch(std::path::Path::new(&self.cwd));
        if let Some(note) = kept_note(&dir) {
            self.info(note);
        }
    }

    /// `/worktree`, with what follows it.
    pub(super) async fn worktree_command(&mut self, arg: &str) {
        let mut words = arg.split_whitespace();
        match (words.next().unwrap_or_default(), words.next()) {
            ("", _) => self.worktree_status(),
            (word @ ("on" | "off"), _) => {
                self.worktrees.wanted = word == "on";
                let which = if self.worktrees.fresh {
                    "this chat"
                } else {
                    "the next new chat"
                };
                self.info(if self.worktrees.wanted {
                    format!("{which} works in a worktree of its own")
                } else {
                    format!("{which} works in the folder itself")
                });
            }
            (word @ ("always" | "ask" | "never"), _) => {
                let setting = Use::parse(word).unwrap_or_default();
                match setting.save(&self.worktrees.home) {
                    Ok(()) => {
                        self.worktrees.setting = setting;
                        self.info(match setting {
                            Use::Always => "every new chat works in a worktree of its own",
                            Use::Ask => "new chats work in the folder itself unless /worktree on asks for a worktree",
                            Use::Never => "new chats work in the folder itself",
                        });
                    }
                    Err(e) => self.error(format!("cannot keep the setting: {e}")),
                }
            }
            ("commit", _) => {
                if codezal_worktree::find(std::path::Path::new(&self.cwd)).is_none() {
                    self.error("this chat does not work in a worktree");
                } else {
                    self.send_prompt(COMMIT.to_owned());
                }
            }
            ("merge", _) => self.finish_worktree(Finish::Merge).await,
            ("keep", _) => self.finish_worktree(Finish::Keep).await,
            ("discard", Some("yes")) => self.finish_worktree(Finish::Discard).await,
            ("discard", _) => self.info(
                "/worktree discard yes throws the worktree and its branch away, with the work not merged",
            ),
            _ => self.error(
                "/worktree takes on, off, merge, keep, discard, commit, or always, ask, never",
            ),
        }
    }

    fn worktree_status(&mut self) {
        let next = format!(
            "new chats: {}; the next one {}",
            self.worktrees.setting.as_str(),
            if self.worktrees.wanted {
                "gets a worktree"
            } else {
                "works in the folder itself"
            }
        );
        let dir = PathBuf::from(&self.cwd);
        let here = match codezal_worktree::state(&dir) {
            Some(st) => format!(
                "this chat works in {} on branch {}: {} commits to bring to {}, {} files not committed{}",
                st.info.root.display(),
                st.info.branch,
                st.ahead,
                st.info.base,
                st.uncommitted.len(),
                if st.behind > 0 {
                    format!(", {} new commits on {} since it started", st.behind, st.info.base)
                } else {
                    String::new()
                }
            ),
            None => "this chat works in the folder itself".to_owned(),
        };
        self.info(format!("{here}\n{next}"));
    }

    /// Ends the chat's worktree as `how` says; the chat then goes on in the folder the TUI started in, the
    /// session opened again there, since the folder it was in is gone.
    async fn finish_worktree(&mut self, how: Finish) {
        let dir = PathBuf::from(&self.cwd);
        if codezal_worktree::find(&dir).is_none() {
            self.error("this chat does not work in a worktree");
            return;
        }
        let r = tokio::task::spawn_blocking(move || match how {
            Finish::Merge => codezal_worktree::merge(&dir).map(|n| {
                if n == 0 {
                    "nothing to bring back; the worktree is removed".to_owned()
                } else {
                    format!("{n} commits brought back; the worktree is removed")
                }
            }),
            Finish::Keep => codezal_worktree::set_aside(&dir).map(|branch| {
                format!("the worktree is removed; its work stays on branch {branch}")
            }),
            Finish::Discard => codezal_worktree::discard(&dir)
                .map(|()| "the worktree and its branch are thrown away".to_owned())
                .map_err(Refused::Failed),
        })
        .await;
        match r {
            Ok(Ok(done)) => {
                self.info(done);
                self.cwd = self.worktrees.project.clone();
                self.branch = super::git_branch(std::path::Path::new(&self.cwd));
                self.worktrees.reset();
                if let Some(id) = self.session.clone() {
                    self.load(id);
                }
            }
            Ok(Err(Refused::Uncommitted(files))) => self.error(format!(
                "{} changed files are not committed yet ({}); /worktree commit asks the agent to commit them",
                files.len(),
                files.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
            )),
            Ok(Err(Refused::Conflict(_))) => self.error(
                "the work conflicts with what its base got since; ask the agent to rebase onto the base and \
                 resolve the conflicts, then /worktree merge again",
            ),
            Ok(Err(why)) => self.error(why.to_string()),
            Err(e) => self.error(format!("cannot finish the worktree: {e}")),
        }
    }

    /// When the TUI ends: the chat's worktree is removed if it changed nothing, and what stays is said.
    pub(crate) fn worktree_at_exit(&self) -> Option<String> {
        if self.cwd == self.worktrees.project {
            return None;
        }
        kept_note(std::path::Path::new(&self.cwd))
    }
}

/// The folder of session `id` when it is a chat's worktree that is still there, as the agent lists it.
pub(super) async fn kept_cwd(client: &codezal_client::AcpClient, id: &str) -> Option<String> {
    let list = client
        .request(
            codezal_protocol::acp::method::SESSION_LIST,
            serde_json::json!({}),
        )
        .await
        .ok()?;
    let cwd = list
        .get("sessions")?
        .as_array()?
        .iter()
        .find(|s| s.get("sessionId").and_then(serde_json::Value::as_str) == Some(id))?
        .get("cwd")?
        .as_str()?
        .to_owned();
    (codezal_worktree::project_of(&cwd) != cwd && std::path::Path::new(&cwd).is_dir())
        .then_some(cwd)
}

#[derive(Clone, Copy)]
enum Finish {
    Merge,
    Keep,
    Discard,
}

/// Removes the chat worktree `dir` is in when it changed nothing; otherwise a line saying where its work stays.
fn kept_note(dir: &std::path::Path) -> Option<String> {
    let st = codezal_worktree::state(dir)?;
    if codezal_worktree::tidy(dir) {
        return None;
    }
    Some(format!(
        "the worktree {} keeps its work on branch {}; open that chat again and use /worktree merge, or merge the \
         branch into {} yourself",
        st.info.root.display(),
        st.info.branch,
        st.info.base
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_always_gives_the_first_chat_a_worktree() {
        let home = tempfile::tempdir().unwrap();
        assert!(Worktrees::new(home.path().into(), "/p").wanted);
        Use::Ask.save(home.path()).unwrap();
        assert!(!Worktrees::new(home.path().into(), "/p").wanted);
        Use::Never.save(home.path()).unwrap();
        assert!(!Worktrees::new(home.path().into(), "/p").wanted);
    }

    #[test]
    fn a_tui_started_in_a_worktree_works_there_and_goes_back_to_its_project() {
        let home = tempfile::tempdir().unwrap();
        let w = Worktrees::new(home.path().into(), "/p/.codezal/worktrees/abc/src");
        assert!(!w.wanted);
        assert_eq!(w.project, "/p/src");
    }
}
