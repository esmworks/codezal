//! `!command`: a command of yours run in the working folder from the input, as in a shell. It is shown as a call
//! of its own, and what it printed goes to the model with your next message, so you can show it something without
//! asking it to run the command.

use std::path::Path;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::*;

/// How much of a command's output goes to the model: its end, where results and errors are.
const CONTEXT_CHARS: usize = 20_000;

/// A command running, to stop with Esc.
pub struct ShellRun {
    id: String,
    started: Instant,
    cancel: CancellationToken,
}

/// What a finished command gives.
pub struct ShellDone {
    pub id: String,
    pub command: String,
    pub output: String,
    /// The exit code; `None` when it could not run or was ended by a signal.
    pub code: Option<i32>,
}

impl App {
    pub(super) fn run_shell(&mut self, command: String) {
        if command.is_empty() {
            self.error("usage: !<command>, run in the working folder");
            return;
        }
        if self.shell.is_some() {
            self.error("a command of yours is running; Esc stops it");
            return;
        }
        // Numbered by a count of its own rather than by its place in the transcript: a command stopped when the
        // session was left still reports, and must not be taken for a later one at the same place.
        static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = format!(
            "shell-{}",
            RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        self.entries.push(Entry::Tool {
            id: id.clone(),
            title: command.clone(),
            kind: Some(ToolKind::Execute),
            detail: String::new(),
            status: ToolCallStatus::InProgress,
            output: String::new(),
            took: None,
            children: Vec::new(),
            subagent: false,
            sub_session: None,
            started: None,
            looks: false,
            about: String::new(),
            diff: None,
        });
        self.scroll_up.set(0);
        let (tx, cwd, run_id) = (self.done_tx.clone(), self.cwd.clone(), id.clone());
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            let (output, code) = run(&command, &cwd, stop).await;
            let _ = tx.send(Done::Shell(ShellDone {
                id: run_id,
                command,
                output,
                code,
            }));
        });
        self.shell = Some(ShellRun {
            id,
            started: Instant::now(),
            cancel,
        });
    }

    pub(super) fn shell_done(&mut self, d: ShellDone) {
        let took = match self.shell.take() {
            Some(run) if run.id == d.id => run.started.elapsed(),
            other => {
                // Stopped meanwhile: it was already marked.
                self.shell = other;
                return;
            }
        };
        let failed = d.code != Some(0);
        if let Some(Entry::Tool {
            status,
            output,
            took: t,
            ..
        }) = self.tool_mut(&d.id)
        {
            *status = if failed {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Completed
            };
            *output = d.output.clone();
            *t = Some(took);
        }
        self.shell_context.push(context(&d));
        if self.shell_context.len() == 1 {
            self.info("its output goes to the model with your next message");
        }
    }

    /// Leaving a session for another: what your commands printed was for the one left, so none of it goes with
    /// the first message of the next, and a command still running is stopped (its report is dropped).
    pub(super) fn forget_shell(&mut self) {
        if let Some(run) = self.shell.take() {
            run.cancel.cancel();
        }
        self.shell_context.clear();
    }

    /// Esc while a command of yours runs: it is stopped, and nothing of it goes to the model.
    pub(super) fn stop_shell(&mut self) -> bool {
        let Some(run) = self.shell.take() else {
            return false;
        };
        // The task still ends and reports; its report is dropped, since this one is no longer running.
        run.cancel.cancel();
        if let Some(Entry::Tool { status, output, .. }) = self.tool_mut(&run.id) {
            *status = ToolCallStatus::Failed;
            output.push_str("\nstopped");
        }
        true
    }
}

/// The text the model gets for a command the user ran.
fn context(d: &ShellDone) -> String {
    let output = d.output.trim_end();
    let skipped = output.chars().count().saturating_sub(CONTEXT_CHARS);
    let shown: String = output.chars().skip(skipped).collect();
    let cut = if skipped > 0 {
        format!("[the first {skipped} characters are left out]\n")
    } else {
        String::new()
    };
    let end = match d.code {
        Some(0) => String::new(),
        Some(code) => format!("\n[exit code {code}]"),
        None => "\n[it could not run, or was stopped by a signal]".into(),
    };
    format!(
        "I ran this command in the working folder; its output is for you to read, not a request to run it again.\n$ {}\n{cut}{shown}{end}",
        d.command
    )
}

/// The longest a command of yours runs before it is stopped; Esc stops it sooner.
const TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Runs `command` in `cwd` with the shell, giving what it printed and its exit code. It runs in a process group of
/// its own, so stopping it (`cancel`) stops everything it started; only the end of long output is kept, so a
/// command that never stops printing cannot fill memory; and a job it leaves in the background does not hold the
/// command open.
async fn run(command: &str, cwd: &str, cancel: CancellationToken) -> (String, Option<i32>) {
    let spec = codezal_exec::CommandSpec {
        command,
        cwd: Path::new(cwd),
        env: std::env::vars().collect(),
        timeout: TIMEOUT,
        max_output: codezal_exec::DEFAULT_MAX_OUTPUT,
        sandbox: None,
    };
    match codezal_exec::run(spec, cancel, None).await {
        Ok(out) => {
            let mut text = out.output;
            if let Some(Ok(path)) = &out.full_output {
                text = format!(
                    "[only the end is shown; all of it is in {}]\n{text}",
                    path.display()
                );
            }
            let code = match out.outcome {
                codezal_exec::Outcome::Exited(c) => Some(c),
                codezal_exec::Outcome::TimedOut => {
                    text.push_str(&format!(
                        "\n[stopped after {} minutes]",
                        TIMEOUT.as_secs() / 60
                    ));
                    None
                }
                _ => None,
            };
            (text, code)
        }
        Err(e) => (format!("cannot run it: {e}"), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_command_runs_in_the_folder_and_its_output_is_given_with_its_end() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("here.txt"), "").unwrap();
        let cwd = dir.path().display().to_string();
        let (out, code) = run("ls; echo oops >&2; exit 3", &cwd, CancellationToken::new()).await;
        assert_eq!(code, Some(3));
        assert_eq!(out, "here.txt\noops\n");
        let text = context(&ShellDone {
            id: "s".into(),
            command: "make".into(),
            output: format!("{}tail\n", "x".repeat(CONTEXT_CHARS)),
            code: Some(2),
        });
        assert!(text.contains("$ make\n[the first 4 characters are left out]\n"));
        assert!(text.ends_with("xtail\n[exit code 2]"), "{text}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_job_left_running_does_not_hold_the_command_and_stopping_ends_all_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().display().to_string();
        let started = Instant::now();
        let (out, code) = run("sleep 30 & echo started", &cwd, CancellationToken::new()).await;
        assert_eq!((out.as_str(), code), ("started\n", Some(0)));
        assert!(started.elapsed() < Duration::from_secs(10));

        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            stop.cancel();
        });
        let started = Instant::now();
        let (_, code) = run("sh -c 'sleep 30'; echo never", &cwd, cancel).await;
        assert_eq!(code, None);
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
