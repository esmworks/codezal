//! Commands left running in the background while the agent goes on: a dev server, a watcher, a long build. Each
//! runs in a process group of its own like any command, writes its output to a file, and is read, waited on and
//! stopped by a short id. They stop when the [`Jobs`] holding them is dropped, so with the session that started
//! them; when the agent itself is killed, the reaper (Unix) or the job object (Windows) stops them.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{watch, Notify};
use tokio_util::sync::CancellationToken;

use crate::{ProcessGroup, Reaper};

/// Background commands that may run at once in a session.
pub const MAX_RUNNING: usize = 8;
/// Ended commands kept for their output to be read; the oldest go first.
const MAX_KEPT: usize = 32;

/// How a background command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Exited(i32),
    Signalled(i32),
    /// Stopped with [`Jobs::stop`] or with its session.
    Stopped,
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ended::Exited(c) => write!(f, "exited with code {c}"),
            Ended::Signalled(s) => write!(f, "was killed by signal {s}"),
            Ended::Stopped => f.write_str("was stopped"),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Progress {
    /// Bytes written to the output file so far.
    written: u64,
    ended: Option<Ended>,
    /// How long it ran, once it ended.
    lasted: Option<Duration>,
}

struct Job {
    id: String,
    command: String,
    path: PathBuf,
    started: Instant,
    group: ProcessGroup,
    progress: watch::Sender<Progress>,
    stop: CancellationToken,
    /// How far the model has read the output.
    read_to: Mutex<u64>,
    /// Whether the model knows the command ended: it was told, or it read the output after the end.
    told: AtomicBool,
    /// The [`Jobs::news`] of the session that started it.
    news: Arc<Notify>,
}

/// A background command as listed for a person.
#[derive(Debug, Clone, PartialEq)]
pub struct JobInfo {
    pub id: String,
    pub command: String,
    pub path: PathBuf,
    /// How long it has run, or ran once it ended.
    pub running_for: Duration,
    pub bytes: u64,
    pub ended: Option<Ended>,
}

/// What [`Jobs::read`] gives: the output written since the last read, or its end when that is longer than asked.
#[derive(Debug, Clone, PartialEq)]
pub struct JobRead {
    pub output: String,
    /// Bytes of the new output left out at its start.
    pub skipped: u64,
    /// The whole output.
    pub path: PathBuf,
    pub ended: Option<Ended>,
    /// With `until`: whether the text was seen.
    pub found: Option<bool>,
}

/// The background commands of a session.
#[derive(Default)]
pub struct Jobs {
    jobs: Mutex<Vec<Arc<Job>>>,
    next: AtomicU32,
    /// Signalled when a command ends on its own; see [`Jobs::news`].
    news: Arc<Notify>,
}

impl Jobs {
    /// Starts `command` in the background and returns its id and the file its output goes to.
    pub fn start(
        &self,
        command: &str,
        cwd: &Path,
        env: &[(String, String)],
        reaper: Option<Arc<Reaper>>,
    ) -> Result<(String, PathBuf), String> {
        self.start_in(command, cwd, env, reaper, None)
    }

    /// [`Jobs::start`], with the command in `sandbox` when one is given.
    pub fn start_in(
        &self,
        command: &str,
        cwd: &Path,
        env: &[(String, String)],
        reaper: Option<Arc<Reaper>>,
        sandbox: Option<&crate::Sandbox>,
    ) -> Result<(String, PathBuf), String> {
        let running = self.running();
        if running >= MAX_RUNNING {
            return Err(format!(
                "{running} background commands are running already, the most at once; stop one with bash_kill \
                 first"
            ));
        }
        let (path, file) = crate::spill_file()?;
        let crate::Started { child, group, rx } =
            crate::start(command, cwd, env, reaper.as_deref(), sandbox)
                .map_err(|e| e.to_string())?;
        let id = format!("bg{}", self.next.fetch_add(1, Ordering::Relaxed) + 1);
        let job = Arc::new(Job {
            id: id.clone(),
            command: command.to_string(),
            path: path.clone(),
            started: Instant::now(),
            group,
            progress: watch::Sender::new(Progress::default()),
            stop: CancellationToken::new(),
            read_to: Mutex::new(0),
            told: AtomicBool::new(false),
            news: self.news.clone(),
        });
        tokio::spawn(watch_job(job.clone(), child, rx, file, reaper));
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push(job);
            // Forget the oldest ended commands past the limit; their files stay for the model to read.
            while jobs.len() > MAX_KEPT {
                let Some(i) = jobs
                    .iter()
                    .position(|j| j.progress.borrow().ended.is_some())
                else {
                    break;
                };
                jobs.remove(i);
            }
        }
        Ok((id, path))
    }

    fn get(&self, id: &str) -> Result<Arc<Job>, String> {
        self.jobs
            .lock()
            .ok()
            .and_then(|jobs| jobs.iter().find(|j| j.id == id).cloned())
            .ok_or_else(|| format!("there is no background command `{id}`"))
    }

    fn running(&self) -> usize {
        self.jobs.lock().map_or(0, |jobs| {
            jobs.iter()
                .filter(|j| j.progress.borrow().ended.is_none())
                .count()
        })
    }

    /// The output written since the last read, at most its last `max` bytes. With `wait`, first waits that long
    /// for the command to end; with `until`, returns as soon as that text appears in the new output. `cancel`
    /// ends the wait early.
    pub async fn read(
        &self,
        id: &str,
        wait: Duration,
        until: Option<&str>,
        max: usize,
        cancel: &CancellationToken,
    ) -> Result<JobRead, String> {
        let job = self.get(id)?;
        let mut rx = job.progress.subscribe();
        let start = *job.read_to.lock().map_err(|e| e.to_string())?;
        let mut scanned = start;
        let mut found = until.map(|_| false);
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let now = rx.borrow_and_update().clone();
            if let Some(text) = until.filter(|t| !t.is_empty()) {
                // The new part, with enough before it to see the text written across two pieces.
                let from = scanned.saturating_sub(text.len() as u64 - 1).max(start);
                if now.written > scanned {
                    let bytes = read_range(&job.path, from, now.written)?;
                    if String::from_utf8_lossy(&bytes).contains(text) {
                        found = Some(true);
                        break;
                    }
                    scanned = now.written;
                }
            } else if until.is_none() && wait.is_zero() {
                break;
            }
            if now.ended.is_some() {
                break;
            }
            tokio::select! {
                changed = rx.changed() => if changed.is_err() { break },
                _ = tokio::time::sleep_until(deadline) => break,
                _ = cancel.cancelled() => break,
            }
        }
        let now = job.progress.borrow().clone();
        let new = now.written.saturating_sub(start);
        let from = now.written.saturating_sub(max as u64).max(start);
        let mut bytes = read_range(&job.path, from, now.written)?;
        let mut skipped = from - start;
        if skipped > 0 {
            // The kept part starts somewhere inside a line; start at the next whole one.
            if let Some(nl) = bytes.iter().position(|&b| b == b'\n') {
                bytes.drain(..=nl);
                skipped = new - bytes.len() as u64;
            }
        }
        if let Ok(mut r) = job.read_to.lock() {
            *r = now.written;
        }
        if now.ended.is_some() {
            job.told.store(true, Ordering::Relaxed);
        }
        Ok(JobRead {
            output: String::from_utf8_lossy(&bytes).into_owned(),
            skipped,
            path: job.path.clone(),
            ended: now.ended,
            found,
        })
    }

    /// Stops a command and everything it started, and says how it ended.
    pub async fn stop(&self, id: &str) -> Result<Ended, String> {
        let job = self.get(id)?;
        job.stop.cancel();
        let mut rx = job.progress.subscribe();
        let ended = tokio::time::timeout(
            crate::KILL_GRACE + Duration::from_secs(3),
            rx.wait_for(|p| p.ended.is_some()),
        )
        .await;
        match ended {
            Ok(Ok(p)) => Ok(p.ended.clone().unwrap_or(Ended::Stopped)),
            _ => {
                job.group.kill();
                Ok(Ended::Stopped)
            }
        }
    }

    /// Stops every command still running, at once.
    pub fn stop_all(&self) {
        if let Ok(jobs) = self.jobs.lock() {
            for j in jobs.iter() {
                if j.progress.borrow().ended.is_none() {
                    j.stop.cancel();
                    j.group.kill();
                }
            }
        }
    }

    /// One line per command that ended since the model was last told, for a note to it. Each is told once.
    pub fn take_ended(&self) -> Vec<String> {
        let Ok(jobs) = self.jobs.lock() else {
            return Vec::new();
        };
        jobs.iter()
            .filter_map(|j| {
                let ended = j.progress.borrow().ended.clone()?;
                if j.told.swap(true, Ordering::Relaxed) {
                    return None;
                }
                Some(format!("{} `{}` {ended}", j.id, short(&j.command)))
            })
            .collect()
    }

    /// Whether a command ended on its own, not stopped, and the model was not told yet: news worth waking an idle
    /// session for. A stopped command was stopped by the model or the person, who know.
    pub fn has_news(&self) -> bool {
        self.jobs.lock().is_ok_and(|jobs| {
            jobs.iter().any(|j| {
                matches!(
                    j.progress.borrow().ended,
                    Some(Ended::Exited(_) | Ended::Signalled(_))
                ) && !j.told.load(Ordering::Relaxed)
            })
        })
    }

    /// Signalled with `notify_one` each time a command ends on its own: one waiter is meant, and an end while it
    /// does not wait is kept for its next wait. A handle of its own, so waiting does not keep the commands alive.
    pub fn news(&self) -> Arc<Notify> {
        self.news.clone()
    }

    /// Every command kept, oldest first.
    pub fn list(&self) -> Vec<JobInfo> {
        let Ok(jobs) = self.jobs.lock() else {
            return Vec::new();
        };
        jobs.iter()
            .map(|j| {
                let p = j.progress.borrow().clone();
                JobInfo {
                    id: j.id.clone(),
                    command: j.command.clone(),
                    path: j.path.clone(),
                    running_for: p.lasted.unwrap_or_else(|| j.started.elapsed()),
                    bytes: p.written,
                    ended: p.ended,
                }
            })
            .collect()
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// A command's first line, cut to a length that fits in a note.
fn short(command: &str) -> String {
    let line = command.lines().next().unwrap_or_default().trim();
    let mut s: String = line.chars().take(80).collect();
    if s.len() < line.len() || command.trim().lines().count() > 1 {
        s.push('…');
    }
    s
}

fn read_range(path: &Path, from: u64, to: u64) -> Result<Vec<u8>, String> {
    let mut f =
        std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    f.seek(SeekFrom::Start(from))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    f.take(to.saturating_sub(from))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(bytes)
}

/// Writes a command's output to its file as it comes and records how it ends.
async fn watch_job(
    job: Arc<Job>,
    mut child: tokio::process::Child,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    mut file: std::fs::File,
    reaper: Option<Arc<Reaper>>,
) {
    let mut write = |chunk: &[u8]| {
        // A full disk loses output, not the command.
        if file.write_all(chunk).is_ok() {
            job.progress
                .send_modify(|p| p.written += chunk.len() as u64);
        }
    };
    let mut pipes_open = true;
    let mut stopped = false;
    let status = loop {
        tokio::select! {
            chunk = rx.recv(), if pipes_open => match chunk {
                Some(c) => write(&c),
                None => pipes_open = false,
            },
            status = child.wait() => break status.ok(),
            _ = job.stop.cancelled(), if !stopped => {
                stopped = true;
                crate::terminate(&job.group).await;
            }
        }
    };
    if pipes_open {
        let drain = tokio::time::sleep(crate::DRAIN_AFTER_EXIT);
        tokio::pin!(drain);
        loop {
            tokio::select! {
                chunk = rx.recv() => match chunk { Some(c) => write(&c), None => break },
                _ = &mut drain => break,
            }
        }
    }
    // What the command left running in its group ends with it: the command is what was asked to run.
    job.group.kill();
    if let Some(r) = &reaper {
        r.unregister(job.group.id());
    }
    let ended = if stopped {
        Ended::Stopped
    } else {
        match status.map(|s| (s.code(), crate::signal_of(&s))) {
            Some((Some(c), _)) => Ended::Exited(c),
            Some((None, Some(s))) => Ended::Signalled(s),
            _ => Ended::Exited(-1),
        }
    };
    let lasted = job.started.elapsed();
    let on_its_own = ended != Ended::Stopped;
    job.progress.send_modify(|p| {
        p.ended = Some(ended);
        p.lasted = Some(lasted);
    });
    if on_its_own {
        job.news.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Vec<(String, String)> {
        crate::scrubbed_env()
    }

    #[tokio::test]
    async fn reads_new_output_and_waits_for_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::default();
        let cancel = CancellationToken::new();
        let (id, _) = jobs
            .start("echo one; sleep 0.3; echo two", dir.path(), &env(), None)
            .unwrap();
        assert_eq!(id, "bg1");
        let r = jobs
            .read(&id, Duration::from_secs(10), Some("one"), 1000, &cancel)
            .await
            .unwrap();
        assert_eq!(r.found, Some(true));
        assert!(r.output.contains("one"), "{r:?}");
        assert_eq!(r.ended, None);
        let r = jobs
            .read(&id, Duration::from_secs(10), None, 1000, &cancel)
            .await
            .unwrap();
        assert_eq!(r.output.trim(), "two", "only what came since");
        assert_eq!(r.ended, Some(Ended::Exited(0)));
        assert!(jobs.take_ended().is_empty(), "reading the end tells it");
    }

    #[tokio::test]
    async fn a_command_that_ends_is_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::default();
        let (id, _) = jobs.start("exit 3", dir.path(), &env(), None).unwrap();
        let mut rx = jobs.get(&id).unwrap().progress.subscribe();
        rx.wait_for(|p| p.ended.is_some()).await.unwrap();
        assert!(jobs.has_news());
        assert_eq!(jobs.take_ended(), vec!["bg1 `exit 3` exited with code 3"]);
        assert!(jobs.take_ended().is_empty());
        assert!(!jobs.has_news(), "told, so no longer news");
    }

    #[tokio::test]
    async fn an_end_on_its_own_is_news_and_a_stop_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::default();
        let (id, _) = jobs.start("sleep 30", dir.path(), &env(), None).unwrap();
        jobs.stop(&id).await.unwrap();
        assert!(!jobs.has_news());
        let news = jobs.news();
        let quiet = tokio::time::timeout(Duration::from_millis(200), news.notified()).await;
        assert!(quiet.is_err(), "a stop does not wake");
        jobs.start("exit 0", dir.path(), &env(), None).unwrap();
        tokio::time::timeout(Duration::from_secs(10), news.notified())
            .await
            .expect("an end on its own wakes");
        assert!(jobs.has_news());
    }

    #[tokio::test]
    async fn stopping_ends_the_command_and_what_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::default();
        let (id, _) = jobs
            .start("sleep 30 & sleep 30", dir.path(), &env(), None)
            .unwrap();
        let group = jobs.get(&id).unwrap().group.id();
        let started = Instant::now();
        assert_eq!(jobs.stop(&id).await.unwrap(), Ended::Stopped);
        assert!(started.elapsed() < Duration::from_secs(10));
        #[cfg(unix)]
        {
            // A killed process counts until whoever adopted it reaps it, which takes a moment on a busy machine.
            let gone = || {
                // SAFETY: signal 0 only checks for existence.
                unsafe { libc::killpg(group, 0) != 0 }
            };
            let until = Instant::now() + Duration::from_secs(5);
            while !gone() && Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(gone(), "the group is gone");
        }
        let _ = group;
        assert!(jobs.list()[0].ended.is_some());
    }

    #[tokio::test]
    async fn waiting_for_text_gives_up_at_the_time_given() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::default();
        let cancel = CancellationToken::new();
        let (id, _) = jobs
            .start("echo hi; sleep 30", dir.path(), &env(), None)
            .unwrap();
        let r = jobs
            .read(
                &id,
                Duration::from_millis(500),
                Some("never"),
                1000,
                &cancel,
            )
            .await
            .unwrap();
        assert_eq!(r.found, Some(false));
        assert_eq!(r.output.trim(), "hi");
        jobs.stop_all();
    }

    #[tokio::test]
    async fn long_output_is_read_from_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::default();
        let cancel = CancellationToken::new();
        let (id, _) = jobs
            .start(
                "for i in $(seq 1 200); do echo line$i; done",
                dir.path(),
                &env(),
                None,
            )
            .unwrap();
        let r = jobs
            .read(&id, Duration::from_secs(10), None, 40, &cancel)
            .await
            .unwrap();
        assert!(r.output.ends_with("line200\n"), "{r:?}");
        assert!(
            r.output.starts_with("line"),
            "starts at a whole line: {r:?}"
        );
        assert!(r.skipped > 0);
    }

    #[tokio::test]
    async fn no_more_than_the_limit_run_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::default();
        for _ in 0..MAX_RUNNING {
            jobs.start("sleep 30", dir.path(), &env(), None).unwrap();
        }
        assert!(jobs.start("sleep 30", dir.path(), &env(), None).is_err());
        jobs.stop_all();
    }
}
