//! The agents the window runs: Codezal's own, always, for its sessions, its providers and the list of chats, and
//! beside it at most one other (a subscription's program, or another of the config file's agents) for the chats
//! started with it. One other at a time keeps a second program from running for nothing: the window shows one
//! chat at a time, and starting the other again costs only its start.
//!
//! An agent whose models are not known yet is also started on its own for a moment, apart from the one a chat
//! uses: it opens one session, whose options name its models, and is stopped. Such a probe never stands for the
//! agent of a chat, so a chat's program is neither started twice nor stopped by it.
//!
//! What each agent sends back is read with the agent it came from, so an answer of the other never stands for
//! Codezal's own: its list of sessions, its stop or its failure stay its own.

use std::collections::{HashMap, HashSet};

use codezal_client::{Launch, Peer};
use rune::Waker;

use crate::agent::{Agent, Incoming};

/// One agent started.
pub struct Running {
    pub agent: Agent,
    /// How it described itself, once it answered `initialize`.
    pub peer: Option<Peer>,
    /// Why it is not ready: starting, or why it stopped.
    pub status: Option<String>,
    /// It stopped, or could not start: asked for again, it is started anew.
    pub gone: bool,
}

impl Running {
    fn start(launch: Result<Launch, String>, wake: Waker) -> Running {
        let status = match &launch {
            Ok(l) => match &l.name {
                None => "Starting codezal…".to_owned(),
                Some(n) => format!("Starting {n}…"),
            },
            Err(why) => why.clone(),
        };
        Running {
            agent: Agent::start(launch, wake),
            peer: None,
            status: Some(status),
            gone: false,
        }
    }
}

#[derive(Default)]
pub struct Pool {
    pub own: Option<Running>,
    /// The other agents, by their names in `agents` or the subscription's: the chat shown's, and those a chat left
    /// mid-turn still runs on.
    others: HashMap<String, Running>,
    /// The agent of each session of another agent that the window knows; a session not here is Codezal's own's.
    pub sessions: HashMap<String, String>,
    /// Agents started only to learn their models, by name.
    pub probes: HashMap<String, Running>,
}

impl Pool {
    pub fn start_own(&mut self, launch: Launch, wake: Waker) {
        self.own = Some(Running::start(Ok(launch), wake));
    }

    /// Starts agent `name` with `launch`, unless it runs. The other agents stop, but for those named in `busy`,
    /// which have a turn running in a chat left.
    pub fn start_other(
        &mut self,
        name: &str,
        launch: Result<Launch, String>,
        wake: Waker,
        busy: &HashSet<String>,
    ) {
        if self.others.get(name).is_some_and(|r| !r.gone) {
            return;
        }
        self.others.retain(|n, _| busy.contains(n));
        self.others
            .insert(name.to_owned(), Running::start(launch, wake));
    }

    /// Stops agent `name` unless it is `keep` or has a turn running in `busy`, as when the last turn left on it
    /// ends.
    pub fn retire(&mut self, name: &str, keep: Option<&str>, busy: &HashSet<String>) {
        if keep != Some(name) && !busy.contains(name) {
            self.others.remove(name);
        }
    }

    /// Agent `name`, or Codezal's own for `None`, if it runs.
    pub fn get(&self, name: Option<&str>) -> Option<&Running> {
        match name {
            None => self.own.as_ref(),
            Some(n) => self.others.get(n),
        }
    }

    pub fn get_mut(&mut self, name: Option<&str>) -> Option<&mut Running> {
        match name {
            None => self.own.as_mut(),
            Some(n) => self.others.get_mut(n),
        }
    }

    /// The agent session `id` belongs to: `None` for Codezal's own.
    pub fn agent_of(&self, id: &str) -> Option<&str> {
        self.sessions.get(id).map(String::as_str)
    }

    /// Starts agent `name` on its own to learn its models, asking it for a session in `cwd`, unless one is on its
    /// way already.
    pub fn probe(&mut self, name: &str, launch: Result<Launch, String>, cwd: &str, wake: Waker) {
        if self.probes.contains_key(name) {
            return;
        }
        let r = Running::start(launch, wake);
        r.agent.ask(crate::agent::Ask::Prepare {
            cwd: cwd.to_owned(),
        });
        self.probes.insert(name.to_owned(), r);
    }

    /// What the probes sent since the last look, each with its agent's name.
    pub fn drain_probes(&self) -> Vec<(String, Incoming)> {
        self.probes
            .iter()
            .flat_map(|(name, r)| r.agent.drain().into_iter().map(|m| (name.clone(), m)))
            .collect()
    }

    /// What every agent sent since the last look, each with the agent it came from.
    pub fn drain(&self) -> Vec<(Option<String>, Incoming)> {
        let mut out: Vec<(Option<String>, Incoming)> = self
            .own
            .iter()
            .flat_map(|r| r.agent.drain())
            .map(|m| (None, m))
            .collect();
        for (name, r) in &self.others {
            out.extend(r.agent.drain().into_iter().map(|m| (Some(name.clone()), m)));
        }
        out
    }
}
