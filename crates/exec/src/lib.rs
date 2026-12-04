//! Shell commands for the agent.
//!
//! Every command starts a new session (`setsid`), so it and everything it spawns share one process group that
//! can be signalled as a whole. A timeout or a cancel sends SIGTERM to the group and SIGKILL shortly after.
//! Groups are also registered with a [`Reaper`], a small watchdog process that kills them when the agent's end
//! of a pipe closes, which covers the agent being killed with SIGKILL, when no cleanup code of its own runs.

mod env;
mod reaper;

pub use env::{is_secret_name, scrubbed_env};
pub use reaper::{reaper_main, Reaper};

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Upper bound on captured output; the middle of longer output is dropped.
pub const DEFAULT_MAX_OUTPUT: usize = 64 * 1024;
/// How long a command may run when the caller gives no timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
/// Time between SIGTERM and SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(2);
/// After the shell exits, output still in flight is read for this long. A background job that inherited the
/// pipe would otherwise keep the read open forever.
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(300);

#[derive(Debug, Clone)]
pub struct CommandSpec<'a> {
    pub command: &'a str,
    pub cwd: &'a Path,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
    pub max_output: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Exited(i32),
    Signalled(i32),
    TimedOut,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub outcome: Outcome,
    /// stdout and stderr interleaved in arrival order.
    pub output: String,
    pub truncated: bool,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.outcome == Outcome::Exited(0)
    }
}

fn shell() -> &'static str {
    if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "/bin/sh"
    }
}

/// Sends `sig` to the process group `pgid`. Errors (group already gone) are ignored.
pub fn kill_group(pgid: i32, sig: i32) {
    if pgid > 1 {
        // SAFETY: plain syscall on a pid we created; a stale pgid only yields ESRCH.
        unsafe {
            libc::killpg(pgid, sig);
        }
    }
}

fn group_alive(pgid: i32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    pgid > 1 && unsafe { libc::killpg(pgid, 0) } == 0
}

/// Runs `spec.command` through the shell and returns once it ends, times out or `cancel` fires.
pub async fn run(
    spec: CommandSpec<'_>,
    cancel: CancellationToken,
    reaper: Option<&Reaper>,
) -> anyhow::Result<CommandOutput> {
    let mut cmd = Command::new(shell());
    cmd.arg("-c")
        .arg(spec.command)
        .current_dir(spec.cwd)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(false);
    // SAFETY: setsid is async-signal-safe and touches only the child.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let pgid = child.id().map(|p| p as i32).unwrap_or(0);
    if let Some(r) = reaper {
        r.register(pgid);
    }

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    type Pipe = Box<dyn tokio::io::AsyncRead + Unpin + Send>;
    let stdout: Option<Pipe> = child.stdout.take().map(|s| Box::new(s) as Pipe);
    let stderr: Option<Pipe> = child.stderr.take().map(|s| Box::new(s) as Pipe);
    for pipe in [stdout, stderr].into_iter().flatten() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut pipe = pipe;
            let mut buf = vec![0u8; 8192];
            loop {
                match pipe.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    drop(tx);

    let mut out = Capture::new(spec.max_output);
    let deadline = tokio::time::sleep(spec.timeout);
    tokio::pin!(deadline);
    let mut forced: Option<Outcome> = None;
    // Once both pipes are closed (the command redirected its output away) the channel stays empty for good;
    // without this flag its branch would be ready on every pass and spin a core until the command exits.
    let mut pipes_open = true;
    let status = loop {
        tokio::select! {
            chunk = rx.recv(), if pipes_open => match chunk {
                Some(c) => out.push(&c),
                None => pipes_open = false,
            },
            status = child.wait() => break status?,
            _ = &mut deadline, if forced.is_none() => {
                forced = Some(Outcome::TimedOut);
                terminate(pgid).await;
            }
            _ = cancel.cancelled(), if forced.is_none() => {
                forced = Some(Outcome::Cancelled);
                terminate(pgid).await;
            }
        }
    };
    let drain = tokio::time::sleep(DRAIN_AFTER_EXIT);
    tokio::pin!(drain);
    // When both pipes already closed there is nothing left to drain.
    if pipes_open {
        loop {
            tokio::select! {
                chunk = rx.recv() => match chunk { Some(c) => out.push(&c), None => break },
                _ = &mut drain => break,
            }
        }
    }
    if forced.is_some() {
        // A job that ignored SIGTERM may still hold the group; it has had its grace period.
        kill_group(pgid, libc::SIGKILL);
    }
    // The group stays registered only while something in it still runs (a background job), so the reaper never
    // signals a group number the system has since given to someone else's processes.
    if let Some(r) = reaper {
        if !group_alive(pgid) {
            r.unregister(pgid);
        }
    }

    use std::os::unix::process::ExitStatusExt;
    let outcome = forced.unwrap_or_else(|| match (status.code(), status.signal()) {
        (Some(c), _) => Outcome::Exited(c),
        (None, Some(s)) => Outcome::Signalled(s),
        (None, None) => Outcome::Exited(-1),
    });
    let (output, truncated) = out.finish();
    Ok(CommandOutput {
        outcome,
        output,
        truncated,
    })
}

async fn terminate(pgid: i32) {
    kill_group(pgid, libc::SIGTERM);
    let start = tokio::time::Instant::now();
    while group_alive(pgid) && start.elapsed() < KILL_GRACE {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    kill_group(pgid, libc::SIGKILL);
}

/// Keeps the head and the tail of long output.
struct Capture {
    max: usize,
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: usize,
}

impl Capture {
    fn new(max: usize) -> Self {
        Self {
            max: max.max(16),
            head: Vec::new(),
            tail: Default::default(),
            dropped: 0,
        }
    }
    fn push(&mut self, bytes: &[u8]) {
        let half = self.max / 2;
        for &b in bytes {
            if self.head.len() < half {
                self.head.push(b);
            } else {
                self.tail.push_back(b);
                if self.tail.len() > self.max - half {
                    self.tail.pop_front();
                    self.dropped += 1;
                }
            }
        }
    }
    fn finish(self) -> (String, bool) {
        let mut s = String::from_utf8_lossy(&self.head).into_owned();
        if self.dropped > 0 {
            s.push_str(&format!(
                "\n[... {} bytes of output omitted ...]\n",
                self.dropped
            ));
        }
        let tail: Vec<u8> = self.tail.into_iter().collect();
        s.push_str(&String::from_utf8_lossy(&tail));
        (s, self.dropped > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec<'a>(cmd: &'a str, dir: &'a Path, timeout: Duration) -> CommandSpec<'a> {
        CommandSpec {
            command: cmd,
            cwd: dir,
            env: scrubbed_env(),
            timeout,
            max_output: DEFAULT_MAX_OUTPUT,
        }
    }

    fn cpu_seconds() -> f64 {
        // SAFETY: getrusage fills the struct we pass.
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
        let t = |tv: libc::timeval| tv.tv_sec as f64 + tv.tv_usec as f64 / 1e6;
        t(u.ru_utime) + t(u.ru_stime)
    }

    #[tokio::test]
    async fn waiting_on_a_command_without_output_does_not_spin() {
        let tmp = tempfile::tempdir().unwrap();
        let before = cpu_seconds();
        let out = run(
            spec(
                "exec >/dev/null 2>&1; sleep 1",
                tmp.path(),
                Duration::from_secs(10),
            ),
            CancellationToken::new(),
            None,
        )
        .await
        .unwrap();
        assert!(out.success());
        let used = cpu_seconds() - before;
        assert!(used < 0.5, "waiting used {used:.2} s of CPU");
    }

    #[tokio::test]
    async fn captures_output_and_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let r = run(
            spec(
                "echo out; echo err >&2; exit 3",
                dir.path(),
                DEFAULT_TIMEOUT,
            ),
            CancellationToken::new(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Exited(3));
        assert!(r.output.contains("out") && r.output.contains("err"));
    }

    #[tokio::test]
    async fn timeout_kills_the_whole_group() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("pid");
        let cmd = format!("sleep 30 & echo $! > {}; wait", marker.display());
        let r = run(
            spec(&cmd, dir.path(), Duration::from_millis(500)),
            CancellationToken::new(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::TimedOut);
        let pid: i32 = std::fs::read_to_string(&marker)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        // SAFETY: existence check only.
        assert_ne!(
            unsafe { libc::kill(pid, 0) },
            0,
            "background sleep survived the timeout"
        );
    }

    #[tokio::test]
    async fn cancel_stops_a_running_command() {
        let dir = tempfile::tempdir().unwrap();
        let token = CancellationToken::new();
        let t2 = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            t2.cancel();
        });
        let started = std::time::Instant::now();
        let r = run(spec("sleep 30", dir.path(), DEFAULT_TIMEOUT), token, None)
            .await
            .unwrap();
        assert_eq!(r.outcome, Outcome::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn background_job_does_not_hold_the_call_open() {
        let dir = tempfile::tempdir().unwrap();
        let started = std::time::Instant::now();
        let r = run(
            spec("sleep 5 & echo done", dir.path(), DEFAULT_TIMEOUT),
            CancellationToken::new(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::Exited(0));
        assert!(r.output.contains("done"));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn long_output_keeps_head_and_tail() {
        let mut c = Capture::new(100);
        c.push(&[b'a'; 50]);
        c.push(&[b'b'; 500]);
        c.push(&[b'c'; 50]);
        let (s, truncated) = c.finish();
        assert!(truncated);
        assert!(s.starts_with(&"a".repeat(50)));
        assert!(s.ends_with(&"c".repeat(50)));
    }
}
