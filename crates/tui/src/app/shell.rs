//! `!command`: a command of yours run in the working folder from the input, as in a shell. It is shown as a call
//! of its own, and what it printed goes to the model with your next message, so you can show it something without
//! asking it to run the command.

use super::*;

/// How much of a command's output goes to the model: its end, where results and errors are.
const CONTEXT_CHARS: usize = 20_000;

/// A command running, to stop with Esc.
pub struct ShellRun {
    id: String,
    started: Instant,
    task: tokio::task::AbortHandle,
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
        let id = format!("shell-{}", self.entries.len());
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
            diff: None,
        });
        self.scroll_up.set(0);
        let (tx, cwd, run_id) = (self.done_tx.clone(), self.cwd.clone(), id.clone());
        let task = tokio::spawn(async move {
            let (output, code) = run(&command, &cwd).await;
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
            task: task.abort_handle(),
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

    /// Esc while a command of yours runs: it is stopped, and nothing of it goes to the model.
    pub(super) fn stop_shell(&mut self) -> bool {
        let Some(run) = self.shell.take() else {
            return false;
        };
        run.task.abort();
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

/// Runs `command` in `cwd` with the user's shell, giving what it printed (its errors after its output) and its exit
/// code. Stopping the task stops the command.
async fn run(command: &str, cwd: &str) -> (String, Option<i32>) {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        let mut c = tokio::process::Command::new(shell);
        c.arg("-c").arg(command);
        c
    };
    cmd.current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    match cmd.output().await {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            let err = String::from_utf8_lossy(&out.stderr);
            if !err.trim().is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            (text, out.status.code())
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
        let (out, code) = run("ls; echo oops >&2; exit 3", &cwd).await;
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
}
