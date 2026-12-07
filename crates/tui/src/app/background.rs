//! The commands the agent runs in the background: their list, one's output, and stopping one.

use super::*;

/// What the list of background commands says while there is none.
pub(super) const NO_JOBS: &str =
    "none: the agent runs a command in the background when it should keep running, as a server";

impl App {
    /// Keys while a background command's output is open: ↑, q or Ctrl+C back to the transcript, ↓ to the list of
    /// them, and Esc twice stops it while it runs, once going back when it has ended.
    pub(super) fn on_job_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(id) = self.job_view().map(|v| v.id.clone()) else {
            return;
        };
        let last_esc = self.last_esc.take();
        match key.code {
            KeyCode::Esc => {
                let now = tokio::time::Instant::now();
                if !self.job_runs(&id) {
                    self.close_job_view();
                } else if last_esc.is_some_and(|t| now - t < FLASH) {
                    self.flash = None;
                    self.stop_job(id);
                } else {
                    self.last_esc = Some(now);
                    self.flash = Some(("Esc again stops this command".into(), now + FLASH));
                }
            }
            KeyCode::Char('q') | KeyCode::Up => self.close_job_view(),
            KeyCode::Char('c') if ctrl => self.close_job_view(),
            KeyCode::Down => self.open_jobs(),
            KeyCode::PageUp => self.scroll(10),
            KeyCode::PageDown => self.scroll(-10),
            KeyCode::Home => self.sub_scroll.set(usize::MAX),
            KeyCode::End => self.sub_scroll.set(0),
            // The keys bound to the latest work here too, as the bar that names them says.
            _ if crate::keys::current().action(&key) == Some(crate::keys::Action::ScrollBottom) => {
                self.jump_to_latest()
            }
            _ => {}
        }
    }

    pub(super) fn job(&self, id: &str) -> Option<&codezal_protocol::Job> {
        self.jobs.iter().find(|j| j.id == id)
    }

    pub(super) fn job_runs(&self, id: &str) -> bool {
        self.job(id).is_some_and(|j| j.ended.is_none())
    }

    /// Whether background commands are watched: the turn may start one, one runs, or one's output is open.
    pub(super) fn watching_jobs(&self) -> bool {
        self.session.is_some()
            && (self.busy() || crate::jobs::running(&self.jobs) > 0 || self.job_view().is_some())
    }

    /// Each second while something is watched: the open output is read again, and every other second the
    /// commands are listed again.
    pub(super) fn on_second(&mut self) {
        if !self.watching_jobs() {
            return;
        }
        self.ticks += 1;
        self.read_job();
        if self.ticks.is_multiple_of(2) {
            self.fetch_jobs();
        }
    }

    /// Asks the agent for the session's background commands, unless a list is on its way.
    pub(super) fn fetch_jobs(&mut self) {
        // Only Codezal's agent runs commands in the background for the TUI to list.
        let Some(session) = self.session.clone().filter(|_| self.peer.codezal) else {
            return;
        };
        if self.jobs_asked {
            return;
        }
        self.jobs_asked = true;
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(method::SESSION_JOBS, json!({"sessionId": session}))
                .await;
            let _ = tx.send(Done::Jobs(session, r));
        });
    }

    pub(super) fn jobs_listed(&mut self, session: String, r: Result<Value, RpcError>) {
        self.jobs_asked = false;
        if self.session.as_deref() != Some(session.as_str()) {
            // Listed for a session left meanwhile: the one open now is listed instead.
            self.fetch_jobs();
            return;
        }
        // An agent without background commands, or one that failed to list them, shows none.
        let listed = r
            .ok()
            .and_then(|v| serde_json::from_value::<codezal_protocol::JobsResult>(v).ok());
        let (jobs, alarm) = listed.map_or((Vec::new(), None), |r| (r.jobs, r.alarm));
        self.jobs = jobs;
        self.alarm = alarm.map(crate::jobs::Alarm::from_listed);
        self.read_job();
        let rows = crate::jobs::rows(&self.jobs, self.alarm.as_ref());
        if let Some(top) = self
            .picker
            .last_mut()
            .filter(|p| p.kind == crate::picker::Kind::Jobs)
        {
            top.info = rows.is_empty().then(|| NO_JOBS.into());
            top.update_rows(rows);
        }
    }

    /// The session's background commands, running ones first, to see one's output or stop it.
    pub(super) fn open_jobs(&mut self) {
        if self.session.is_none() {
            self.error("no session yet");
            return;
        }
        let mut screen =
            crate::picker::Screen::new(crate::picker::Kind::Jobs, "Background commands");
        let rows = crate::jobs::rows(&self.jobs, self.alarm.as_ref());
        screen.info = rows.is_empty().then(|| NO_JOBS.into());
        screen.set_rows(rows);
        self.picker.push(screen);
        self.fetch_jobs();
    }

    /// Opens background command `id`'s output in place of the transcript.
    pub(super) fn open_job(&mut self, id: String) {
        self.page = Page::Job(crate::jobs::JobView {
            id,
            session: self.session.clone(),
            lines: Vec::new(),
            note: Some("nothing yet".into()),
        });
        self.sub_scroll.set(0);
        self.sub_rows.set(0);
        self.read_job();
    }

    /// Reads the open command's output again from its file, which the agent writes on this machine.
    pub(super) fn read_job(&mut self) {
        let Some(id) = self.job_view().map(|v| v.id.clone()) else {
            return;
        };
        let path = self.job(&id).map(|j| j.path.clone());
        let Page::Job(v) = &mut self.page else { return };
        let Some(path) = path else {
            if v.lines.is_empty() {
                v.note = Some("reading it…".into());
            }
            return;
        };
        match crate::jobs::tail(std::path::Path::new(&path)) {
            Ok(lines) => {
                v.note = lines.is_empty().then(|| "nothing yet".into());
                v.lines = lines;
            }
            Err(e) => v.note = Some(format!("cannot read {path}: {e}")),
        }
    }

    /// Asks the agent to stop background command `id` and what it started, or to take back the alarm.
    pub(super) fn stop_job(&mut self, id: String) {
        if id == crate::jobs::ALARM_ROW {
            self.cancel_alarm();
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        let (client, tx) = (self.client.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let r = client
                .request(
                    method::SESSION_STOP_JOB,
                    json!({"sessionId": session, "id": id}),
                )
                .await;
            let _ = tx.send(Done::Stopped(r));
        });
    }
}
