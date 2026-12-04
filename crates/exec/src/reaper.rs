//! Watchdog that kills command process groups once the agent is gone.
//!
//! The agent starts `<own executable> <reaper subcommand>` with a pipe on its stdin and writes `+<pgid>` and
//! `-<pgid>` lines as groups start and end. When the pipe closes, because the agent exited or was killed, the
//! reaper sends SIGTERM and then SIGKILL to every group still listed. The reaper runs in its own session, so
//! a Ctrl-C in the terminal does not take it down before it has done its job.
//!
//! Windows needs no reaper: a command's job object ends its processes when codezal's handle to it closes,
//! which the system does when codezal exits in any way. There [`Reaper::start`] starts nothing.

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::sync::Mutex;
use std::time::Duration;

pub struct Reaper {
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
}

impl Reaper {
    /// Starts nothing: see the module notes.
    #[cfg(not(unix))]
    pub fn start(_exe: &Path, _args: &[&str]) -> std::io::Result<Reaper> {
        Ok(Reaper {
            stdin: Mutex::new(None),
            child: Mutex::new(None),
        })
    }

    /// Starts the watchdog as `exe args...`.
    #[cfg(unix)]
    pub fn start(exe: &Path, args: &[&str]) -> std::io::Result<Reaper> {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid is async-signal-safe and touches only the child.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take();
        Ok(Reaper {
            stdin: Mutex::new(stdin),
            child: Mutex::new(Some(child)),
        })
    }

    fn send(&self, line: String) {
        if let Ok(mut guard) = self.stdin.lock() {
            if let Some(stdin) = guard.as_mut() {
                if stdin
                    .write_all(line.as_bytes())
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    tracing::warn!("reaper is gone; commands may outlive codezal");
                    *guard = None;
                }
            }
        }
    }

    pub fn register(&self, pgid: i32) {
        if pgid > 1 {
            self.send(format!("+{pgid}\n"));
        }
    }

    pub fn unregister(&self, pgid: i32) {
        if pgid > 1 {
            self.send(format!("-{pgid}\n"));
        }
    }

    /// Closes the pipe, which makes the reaper kill every group still listed, and waits for it.
    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.stdin.lock() {
            guard.take();
        }
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.wait();
            }
        }
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Body of the reaper process. Reads stdin until it closes, then kills the remaining groups.
pub fn reaper_main() -> ! {
    #[cfg(unix)]
    // SAFETY: ignoring signals in a single-threaded process before any work.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let mut groups = BTreeSet::new();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if let Some(n) = line.strip_prefix('+').and_then(|n| n.parse::<i32>().ok()) {
            groups.insert(n);
        } else if let Some(n) = line.strip_prefix('-').and_then(|n| n.parse::<i32>().ok()) {
            groups.remove(&n);
        }
    }
    #[cfg(unix)]
    {
        use crate::group::signal;
        for &g in &groups {
            signal(g, libc::SIGTERM);
        }
        if !groups.is_empty() {
            std::thread::sleep(Duration::from_millis(500));
            for &g in &groups {
                signal(g, libc::SIGKILL);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (groups, Duration::ZERO);
    std::process::exit(0)
}
