//! Shell commands for the agent.
//!
//! Every command runs in a [`ProcessGroup`] with everything it spawns, so it can be stopped as a whole. A timeout
//! or a cancel asks the group to stop (SIGTERM) and kills it shortly after. On Unix groups are also registered
//! with a [`Reaper`], a small watchdog process that kills them when the agent's end of a pipe closes, which
//! covers the agent being killed with SIGKILL, when no cleanup code of its own runs. On Windows the group's job
//! object does that by itself.

mod background;
mod env;
mod group;
mod reaper;
mod sandbox;
mod shell;

pub use background::{Ended, JobInfo, JobRead, Jobs};
pub use env::{is_secret_name, scrubbed_env};
pub use group::ProcessGroup;
pub use reaper::{reaper_main, Reaper};
pub use sandbox::{refused as sandbox_refused, Sandbox};
pub use shell::{native_path, program, shell};

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Output kept in memory: the last this many bytes. Longer output is written whole to a file as well.
pub const DEFAULT_MAX_OUTPUT: usize = 50 * 1024;
/// How long a command may run when the caller gives no timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
/// Time between asking a command to stop and killing it.
const KILL_GRACE: Duration = Duration::from_secs(2);
/// After the shell exits, output still in flight is read for this long. A background job that inherited the
/// pipe would otherwise keep the read open forever.
pub(crate) const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(300);

#[derive(Debug, Clone)]
pub struct CommandSpec<'a> {
    pub command: &'a str,
    pub cwd: &'a Path,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
    pub max_output: usize,
    /// Runs the command in this sandbox ([`Sandbox`]); `None` runs it as the account that started codezal.
    pub sandbox: Option<&'a Sandbox>,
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
    /// stdout and stderr interleaved in arrival order; when `truncated`, only the end.
    pub output: String,
    pub truncated: bool,
    /// Lines the command wrote in all.
    pub total_lines: usize,
    /// Where the whole output was saved when it did not fit, or why it could not be.
    pub full_output: Option<Result<PathBuf, String>>,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.outcome == Outcome::Exited(0)
    }
}

/// Runs `spec.command` through the shell and returns once it ends, times out or `cancel` fires.
pub async fn run(
    spec: CommandSpec<'_>,
    cancel: CancellationToken,
    reaper: Option<&Reaper>,
) -> anyhow::Result<CommandOutput> {
    let Started {
        mut child,
        group,
        mut rx,
    } = start(spec.command, spec.cwd, &spec.env, reaper, spec.sandbox)?;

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
                terminate(&group).await;
            }
            _ = cancel.cancelled(), if forced.is_none() => {
                forced = Some(Outcome::Cancelled);
                terminate(&group).await;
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
        group.kill();
    }
    // The group stays registered only while something in it still runs (a background job), so the reaper never
    // signals a group number the system has since given to someone else's processes.
    if group.alive() {
        group.keep_until_exit();
    } else if let Some(r) = reaper {
        r.unregister(group.id());
    }

    let outcome = forced.unwrap_or_else(|| match (status.code(), signal_of(&status)) {
        (Some(c), _) => Outcome::Exited(c),
        (None, Some(s)) => Outcome::Signalled(s),
        (None, None) => Outcome::Exited(-1),
    });
    Ok(out.finish(outcome))
}

/// A command started through the shell in a process group of its own, with its output coming in on `rx` as it
/// is written (stdout and stderr interleaved).
pub(crate) struct Started {
    pub child: tokio::process::Child,
    pub group: ProcessGroup,
    pub rx: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
}

pub(crate) fn start(
    command: &str,
    cwd: &Path,
    env: &[(String, String)],
    reaper: Option<&Reaper>,
    sandbox: Option<&Sandbox>,
) -> anyhow::Result<Started> {
    let shell = shell().map_err(|e| anyhow::anyhow!(e))?;
    let mut cmd = match sandbox {
        Some(s) if Sandbox::available() => {
            let (program, args) = s.wrap(&shell);
            let mut c = Command::new(program);
            c.args(args);
            c
        }
        Some(_) => anyhow::bail!("commands cannot be run in a sandbox on this system"),
        None => Command::new(shell),
    };
    cmd.arg("-c")
        .arg(command)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(false);
    ProcessGroup::prepare(&mut cmd);
    let mut child = cmd.spawn()?;
    let group = ProcessGroup::attach(&child);
    if let Some(r) = reaper {
        r.register(group.id());
    }

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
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
                        let Some(chunk) = buf.get(..n) else { break };
                        if tx.send(chunk.to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    Ok(Started { child, group, rx })
}

#[cfg(unix)]
fn signal_of(status: &std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

#[cfg(not(unix))]
fn signal_of(_: &std::process::ExitStatus) -> Option<i32> {
    None
}

pub(crate) async fn terminate(group: &ProcessGroup) {
    group.terminate();
    let start = tokio::time::Instant::now();
    while group.alive() && start.elapsed() < KILL_GRACE {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    group.kill();
}

/// Keeps the head and the tail of long output.
/// Keeps the last `max` bytes of output. Once the output outgrows that, everything (what came before included) is
/// also written to a file, so the model can be shown the end and pointed at the rest.
struct Capture {
    max: usize,
    tail: std::collections::VecDeque<u8>,
    total: usize,
    newlines: usize,
    last: Option<u8>,
    file: Option<Result<(PathBuf, std::fs::File), String>>,
}

impl Capture {
    fn new(max: usize) -> Self {
        Self {
            max: max.max(16),
            tail: Default::default(),
            total: 0,
            newlines: 0,
            last: None,
            file: None,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        use std::io::Write;
        if bytes.is_empty() {
            return;
        }
        if self.file.is_none() && self.total + bytes.len() > self.max {
            // Nothing has been dropped yet: the buffer still holds all output so far.
            self.file = Some(spill_file().map(|(path, mut f)| {
                let (a, b) = self.tail.as_slices();
                let _ = f.write_all(a).and_then(|_| f.write_all(b));
                (path, f)
            }));
        }
        if let Some(Ok((_, f))) = &mut self.file {
            if let Err(e) = f.write_all(bytes) {
                self.file = Some(Err(e.to_string()));
            }
        }
        self.total += bytes.len();
        self.newlines += bytes.iter().filter(|&&b| b == b'\n').count();
        self.last = bytes.last().copied();
        self.tail.extend(bytes);
        let excess = self.tail.len().saturating_sub(self.max);
        self.tail.drain(..excess);
    }

    fn finish(self, outcome: Outcome) -> CommandOutput {
        let truncated = self.total > self.max;
        let mut bytes: Vec<u8> = self.tail.into_iter().collect();
        if truncated {
            // The kept part starts somewhere inside a line; start at the next whole one.
            if let Some(nl) = bytes.iter().position(|&b| b == b'\n') {
                bytes.drain(..=nl);
            }
        }
        let total_lines = self.newlines + usize::from(self.last.is_some_and(|b| b != b'\n'));
        CommandOutput {
            outcome,
            output: String::from_utf8_lossy(&bytes).into_owned(),
            truncated,
            total_lines,
            full_output: self.file.map(|r| r.map(|(p, _)| p)),
        }
    }
}

/// Saves output that was cut for another reason than its size (too many lines) to a file like the ones long
/// output goes to.
pub fn save_output(text: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    let (path, mut f) = spill_file()?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// The per-user folder under the temporary directory where long command output is saved for the model to read.
pub fn spill_dir() -> PathBuf {
    #[cfg(unix)]
    // SAFETY: getuid has no failure mode.
    return std::env::temp_dir().join(format!("codezal-{}", unsafe { libc::getuid() }));
    // Windows gives each user a temporary folder of their own.
    #[cfg(not(unix))]
    return std::env::temp_dir().join("codezal");
}

/// A new file, readable only by this user, in [`spill_dir`].
pub(crate) fn spill_file() -> Result<(PathBuf, std::fs::File), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = spill_dir();
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(&dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!(
        "bash-{}-{stamp}-{}.log",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .open(&path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    Ok((path, file))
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
            sandbox: None,
        }
    }

    #[cfg(unix)]
    fn cpu_seconds() -> f64 {
        // SAFETY: getrusage fills the struct we pass.
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
        let t = |tv: libc::timeval| tv.tv_sec as f64 + tv.tv_usec as f64 / 1e6;
        t(u.ru_utime) + t(u.ru_stime)
    }

    #[cfg(unix)]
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

    #[cfg(unix)]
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

    /// On Windows the job object has to take the background child down with the shell.
    #[cfg(windows)]
    #[tokio::test]
    async fn timeout_kills_the_whole_job() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("pid");
        // Git Bash numbers its processes itself; /proc/<pid>/winpid holds the Windows process id.
        let cmd = format!(
            "sleep 30 & sleep 0.5; cat /proc/$!/winpid > '{}'; wait",
            marker.display().to_string().replace('\\', "/")
        );
        let r = run(
            spec(&cmd, dir.path(), Duration::from_secs(3)),
            CancellationToken::new(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(r.outcome, Outcome::TimedOut);
        let pid: u32 = std::fs::read_to_string(&marker)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !process_running(pid),
            "background sleep survived the timeout"
        );
    }

    #[cfg(windows)]
    fn process_running(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: plain Win32 calls; the handle is closed again.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(process, &mut code) != 0;
            CloseHandle(process);
            ok && code == STILL_ACTIVE as u32
        }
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
    fn long_output_keeps_the_end_and_saves_the_whole() {
        let mut c = Capture::new(100);
        let all: String = (0..60).map(|i| format!("line {i}\n")).collect();
        for chunk in all.as_bytes().chunks(7) {
            c.push(chunk);
        }
        let out = c.finish(Outcome::Exited(0));
        assert!(out.truncated);
        assert_eq!(out.total_lines, 60);
        assert!(out.output.ends_with("line 59\n"));
        assert!(out.output.starts_with("line "), "{}", out.output);
        assert!(out.output.len() <= 100);
        let path = out.full_output.unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), all);
        let _ = std::fs::remove_file(path);

        let mut short = Capture::new(100);
        short.push(b"a\nb");
        let out = short.finish(Outcome::Exited(0));
        assert!(!out.truncated && out.full_output.is_none());
        assert_eq!((out.output.as_str(), out.total_lines), ("a\nb", 2));
    }
}
