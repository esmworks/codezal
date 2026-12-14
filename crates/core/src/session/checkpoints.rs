//! Going back: the file snapshots taken at each message and turn's end, rewinding to a message, branching from
//! one, and putting a rewind back.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use codezal_protocol::RpcError;
use codezal_providers::Item;

use crate::folders;
use crate::snapshot::{CaptureError, Snapshots};
use crate::Engine;

use super::{EndTurn, Session, State};

/// The history and files as they were before a rewind.
#[derive(Debug, Clone)]
pub struct Redo {
    items: Vec<Item>,
    /// The snapshot of the files taken just before the rewind put older ones back, and the files it changed;
    /// `None` when it left the files alone.
    files: Option<(String, Vec<String>)>,
}

/// A message of the user's that the session can go back to.
#[derive(Debug, Clone, PartialEq)]
pub struct Checkpoint {
    /// Its place in the history.
    pub index: usize,
    pub text: String,
    /// Whether the files can be put back as they were before it.
    pub files: bool,
}

/// What branching gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Forked {
    /// The branch's session id.
    pub id: String,
    /// The message branched at, for the user to send again or change.
    pub text: String,
}

/// What a rewind did.
#[derive(Debug, Clone, PartialEq)]
pub struct Rewound {
    /// The message gone back to, for the user to send again or change.
    pub text: String,
    /// The files written back or deleted, relative to the repository's folder.
    pub paths: Vec<String>,
}

/// The turns from a message on, as the snapshots each began and ended with, for going back to put back only what
/// changed during them. A turn whose end is not known (it failed to be taken, or snapshots were turned off later)
/// runs to the next message's snapshot, the last one to now.
fn turn_spans(
    items: &[Item],
    ends: &HashMap<String, String>,
    snapshots_off: bool,
) -> crate::snapshot::Scope {
    let starts: Vec<&String> = items
        .iter()
        .filter_map(|item| match item {
            Item::User {
                checkpoint: Some(c),
                ..
            } => Some(c),
            _ => None,
        })
        .collect();
    let spans = starts
        .iter()
        .enumerate()
        .map(|(n, start)| {
            let last = n + 1 == starts.len();
            // With snapshots off, messages after the last one with a snapshot have none: their turns run to now.
            let end = if last && snapshots_off {
                None
            } else {
                ends.get(*start)
                    .or_else(|| starts.get(n + 1).copied())
                    .cloned()
            };
            ((*start).clone(), end)
        })
        .collect();
    crate::snapshot::Scope::Turns(spans)
}

impl Session {
    /// The store of file snapshots for this session's folder; `None` outside a repository, and for a subagent,
    /// which works inside its parent's turn and is gone back over with it.
    fn snapshots(&self, eng: &Engine) -> Option<&Snapshots> {
        if self.parent.is_some() {
            return None;
        }
        self.snapshots
            .get_or_init(|| {
                Snapshots::for_folder(eng.home(), &self.cwd, codezal_store::home_dir().as_deref())
            })
            .as_ref()
    }

    /// A snapshot of the files for the message about to be added, or `None` when none can be taken. One that
    /// fails or takes too long turns snapshots off for the rest of the session, so that later messages do not
    /// wait for it again.
    pub(super) async fn checkpoint(&self, eng: &Engine) -> Option<String> {
        if self.snapshots_off.load(Ordering::Relaxed) {
            return None;
        }
        let s = self.snapshots(eng)?;
        let why = match s.capture(&self.id, None, "start").await {
            Ok(tree) => return Some(tree),
            Err(CaptureError::Busy) => {
                tracing::warn!(
                    "session {}: no snapshot of the files for this message: the store stayed busy",
                    self.id
                );
                return None;
            }
            Err(CaptureError::Failed(e)) => e,
        };
        tracing::warn!(
            "session {}: no snapshot of the files ({why}); going back will restore the conversation only",
            self.id
        );
        self.snapshots_off.store(true, Ordering::Relaxed);
        None
    }

    /// A snapshot of the files as the turn that began with snapshot `start` ends, so that going back puts back
    /// only what changed during turns, not what the user or another session changed between them. Once a day it
    /// also drops the snapshots too old to be kept, after the turn has answered.
    pub(super) async fn turn_ended(&self, eng: &Engine, start: &str) {
        if self.snapshots_off.load(Ordering::Relaxed) {
            return;
        }
        let Some(s) = self.snapshots(eng) else {
            return;
        };
        let why = match s.capture(&self.id, Some(start), "end").await {
            Ok(_) => {
                let s = s.clone();
                tokio::spawn(async move {
                    if let Err(e) = s.prune_if_due().await {
                        tracing::warn!("cannot prune old file snapshots: {e}");
                    }
                });
                return;
            }
            // The turn then runs to the next message's snapshot when going back.
            Err(CaptureError::Busy) => return,
            Err(CaptureError::Failed(e)) => e,
        };
        tracing::warn!(
            "session {}: no snapshot of the files at the end of the turn ({why}); going back to its message \
             will put back what changed until then",
            self.id
        );
        self.snapshots_off.store(true, Ordering::Relaxed);
    }

    /// The files each turn among `items` changed by any means, commands included, by the snapshot its message
    /// began with, as paths relative to the working folder (absolute for those outside it). Empty where no
    /// snapshots are taken; a store that fails or stays busy leaves the lists to the tools' own paths.
    pub(super) async fn turn_changes(
        &self,
        eng: &Engine,
        items: &[Item],
    ) -> HashMap<String, Vec<String>> {
        if self.snapshots_off.load(Ordering::Relaxed) {
            return HashMap::new();
        }
        let Some(s) = self.snapshots(eng) else {
            return HashMap::new();
        };
        let starts: Vec<&str> = items
            .iter()
            .filter_map(|i| match i {
                Item::User {
                    checkpoint: Some(c),
                    ..
                }
                | Item::Summary {
                    turn_checkpoint: Some(c),
                    ..
                } => Some(c.as_str()),
                _ => None,
            })
            .collect();
        if starts.is_empty() {
            return HashMap::new();
        }
        let found = tokio::time::timeout(
            crate::snapshot::CAPTURE_TIMEOUT,
            s.turn_changes(&self.id, &starts),
        )
        .await;
        let changes = match found {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                tracing::warn!(
                    "session {}: cannot list the files turns changed: {e}",
                    self.id
                );
                return HashMap::new();
            }
            Err(_) => {
                tracing::warn!(
                    "session {}: listing the files turns changed took too long",
                    self.id
                );
                return HashMap::new();
            }
        };
        let cwd = folders::real(&self.cwd);
        changes
            .into_iter()
            .map(|(start, paths)| {
                let paths = paths
                    .into_iter()
                    .map(|p| {
                        let full = s.work_tree().join(&p);
                        full.strip_prefix(&cwd)
                            .unwrap_or(&full)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect();
                (start, paths)
            })
            .collect()
    }

    /// The user's messages in the history, oldest first, as places to go back to.
    pub async fn checkpoints(&self) -> Vec<Checkpoint> {
        let st = self.state.lock().await;
        st.items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match item {
                Item::User {
                    content,
                    checkpoint,
                } => Some(Checkpoint {
                    index,
                    text: codezal_providers::history::parts_text(content),
                    files: checkpoint.is_some(),
                }),
                _ => None,
            })
            .collect()
    }

    /// Goes back to the user's message at `index`: the history is cut before it and, with `files`, the files are
    /// put back as they were before it. Until the next message, [`Session::redo`] undoes this.
    pub async fn rewind(
        &self,
        eng: &Engine,
        index: usize,
        files: bool,
    ) -> Result<Rewound, RpcError> {
        // Held as a turn, so that no message is added while the history changes.
        let _reserved = self
            .begin_turn()
            .map_err(|_| RpcError::invalid_request("stop the running turn before going back"))?;
        let _end = EndTurn(self);
        let mut st = self.state.lock().await;
        let Some(Item::User {
            content,
            checkpoint,
        }) = st.items.get(index)
        else {
            return Err(RpcError::invalid_params(
                "there is no message of yours at that place in the history",
            ));
        };
        let text = codezal_providers::history::parts_text(content);
        let checkpoint = checkpoint.clone();
        let restored = if files {
            let tree = checkpoint.ok_or_else(|| {
                RpcError::invalid_params("no snapshot of the files was taken before that message")
            })?;
            let s = self
                .snapshots(eng)
                .ok_or_else(|| RpcError::invalid_params("this folder keeps no file snapshots"))?;
            let ends = s.turn_ends(&self.id).await.map_err(RpcError::internal)?;
            let from_message = st.items.get(index..).ok_or_else(|| {
                RpcError::invalid_params(
                    "there is no message of yours at that place in the history",
                )
            })?;
            let scope = turn_spans(
                from_message,
                &ends,
                self.snapshots_off.load(Ordering::Relaxed),
            );
            Some(
                s.restore(&self.id, &tree, &scope)
                    .await
                    .map_err(RpcError::internal)?,
            )
        } else {
            None
        };
        let before = std::mem::take(&mut st.items);
        st.items = before.iter().take(index).cloned().collect();
        st.redo = Some(Redo {
            items: before,
            files: restored
                .as_ref()
                .map(|r| (r.before.clone(), r.paths.clone())),
        });
        self.history_replaced(eng, &mut st);
        Ok(Rewound {
            text,
            paths: restored.map(|r| r.paths).unwrap_or_default(),
        })
    }

    /// Starts a branch: a new session whose history is this one's before the user's message at `index`, or all of
    /// it with no `index` (a branch after the last reply), with this one left as it is. No file is changed. The copied messages lose their file snapshots: those were
    /// taken under this session's name, and going back to them in the branch could put back files the branch
    /// never had. A subagent session has no branches, since it belongs to its parent's conversation.
    pub async fn fork(&self, eng: &Engine, index: Option<usize>) -> Result<Forked, RpcError> {
        if self.parent.is_some() {
            return Err(RpcError::invalid_request(
                "a subagent's session cannot be branched",
            ));
        }
        // Held as a turn, so that the history copied is not one a turn is half way through.
        let _reserved = self
            .begin_turn()
            .map_err(|_| RpcError::invalid_request("stop the running turn before branching"))?;
        let _end = EndTurn(self);
        let st = self.state.lock().await;
        let (index, text) = match index {
            Some(index) => {
                let Some(Item::User { content, .. }) = st.items.get(index) else {
                    return Err(RpcError::invalid_params(
                        "there is no message of yours at that place in the history",
                    ));
                };
                (index, codezal_providers::history::parts_text(content))
            }
            None => (st.items.len(), String::new()),
        };
        let items: Vec<Item> = st
            .items
            .iter()
            .take(index)
            .cloned()
            .map(|item| match item {
                Item::User { content, .. } => Item::User {
                    content,
                    checkpoint: None,
                },
                other => other,
            })
            .collect();
        let id = uuid::Uuid::new_v4().to_string();
        eng.store
            .branch(&self.id, &id, &items)
            .map_err(|e| RpcError::internal(format!("cannot write the branch: {e:#}")))?;
        Ok(Forked { id, text })
    }

    /// Undoes the last rewind, history and files, if no message was sent since. Returns the files it changed.
    pub async fn redo(&self, eng: &Engine) -> Result<Vec<String>, RpcError> {
        let _reserved = self
            .begin_turn()
            .map_err(|_| RpcError::invalid_request("stop the running turn first"))?;
        let _end = EndTurn(self);
        let mut st = self.state.lock().await;
        let Some(redo) = st.redo.take() else {
            return Err(RpcError::invalid_request("there is nothing to redo"));
        };
        let mut paths = Vec::new();
        if let Some((tree, changed)) = &redo.files {
            let scope = crate::snapshot::Scope::Paths(changed.clone());
            let restored = match self.snapshots(eng) {
                Some(s) => s.restore(&self.id, tree, &scope).await,
                None => Err("this folder keeps no file snapshots".into()),
            };
            match restored {
                Ok(r) => paths = r.paths,
                Err(e) => {
                    st.redo = Some(redo);
                    return Err(RpcError::internal(e));
                }
            }
        }
        st.items = redo.items;
        self.history_replaced(eng, &mut st);
        Ok(paths)
    }

    /// After the history was replaced: the session file is written anew, and nothing measured of the old
    /// history counts any more.
    fn history_replaced(&self, eng: &Engine, st: &mut State) {
        st.context_tokens = 0;
        st.context_len = 0;
        st.compacted = false;
        st.compacted_to = 0;
        if let Err(e) = eng.store.rewrite(&self.id, &st.items) {
            tracing::error!("session {}: cannot write history: {e:#}", self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_without_a_known_end_runs_to_the_next_message() {
        let user = |c: Option<&str>| Item::User {
            content: Vec::new(),
            checkpoint: c.map(String::from),
        };
        let items = [
            user(Some("t1")),
            Item::Assistant { text: "a".into() },
            // A message steered into the turn has no snapshot of its own.
            user(None),
            user(Some("t2")),
            user(Some("t3")),
        ];
        let ends = HashMap::from([("t1".to_string(), "e1".to_string())]);
        let spans = |off| match turn_spans(&items, &ends, off) {
            crate::snapshot::Scope::Turns(s) => s,
            crate::snapshot::Scope::Paths(_) => unreachable!(),
        };
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            spans(false),
            [
                ("t1".into(), some("e1")),
                ("t2".into(), some("t3")),
                ("t3".into(), None)
            ]
        );
        let ends = HashMap::from([("t3".to_string(), "e3".to_string())]);
        let off = match turn_spans(&items, &ends, true) {
            crate::snapshot::Scope::Turns(s) => s,
            crate::snapshot::Scope::Paths(_) => unreachable!(),
        };
        assert_eq!(off.last(), Some(&("t3".to_string(), None)));
    }
}
