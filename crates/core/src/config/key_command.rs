//! Keys printed by a command the config names (`apiKeyCommand`), such as a password manager's or the system
//! keychain's, so a key need sit neither in a file nor in the environment.
//!
//! The config is read when codezal starts, before anything else runs, so the command is waited for there. Each
//! command runs once per process even when the config is read more than once, since a keychain or a password
//! manager may ask the person each time it is run; a failure is kept too, so a command that hangs is waited for
//! once.

use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a command may take; a keychain may wait for the person to allow it.
const TIMEOUT: Duration = Duration::from_secs(60);

static FOUND: OnceLock<Mutex<HashMap<String, Result<String, String>>>> = OnceLock::new();

/// What `command` prints, trimmed: a key, or several, one a line. Or why there is none. The reason never holds what the command printed to
/// its output, which may be the key.
pub(super) fn key(command: &str) -> Result<String, String> {
    let found = FOUND.get_or_init(Default::default);
    if let Some(known) = found.lock().ok().and_then(|f| f.get(command).cloned()) {
        return known;
    }
    let result = run(command, TIMEOUT);
    if let Ok(mut f) = found.lock() {
        f.insert(command.to_string(), result.clone());
    }
    result
}

fn run(command: &str, timeout: Duration) -> Result<String, String> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("it could not be started ({e})"))?;
    let end = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("it took longer than {} seconds", timeout.as_secs()));
            }
            Err(e) => return Err(format!("it could not be waited for ({e})")),
        }
    };
    // A key is short, so the output fits in the pipe while the command runs.
    let mut out = String::new();
    let mut err = String::new();
    if let Some(mut o) = child.stdout.take() {
        let _ = o.read_to_string(&mut out);
    }
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    if !status.success() {
        let said = err.lines().next().unwrap_or("").trim();
        let said: String = said.chars().take(200).collect();
        return Err(if said.is_empty() {
            format!("it failed ({status})")
        } else {
            format!("it failed ({status}): {said}")
        });
    }
    let key = out.trim();
    if key.is_empty() {
        return Err("it printed nothing".into());
    }
    Ok(key.to_string())
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_what_the_command_prints_trimmed() {
        assert_eq!(run("printf ' sk-abc\\n'", TIMEOUT).unwrap(), "sk-abc");
    }

    #[test]
    fn a_failure_says_why_without_the_output() {
        let e = run("echo sk-leaked; echo 'no such item' >&2; exit 3", TIMEOUT).unwrap_err();
        assert!(e.contains("no such item"), "{e}");
        assert!(!e.contains("sk-leaked"), "{e}");
        assert_eq!(run("true", TIMEOUT).unwrap_err(), "it printed nothing");
    }

    #[test]
    fn a_command_that_hangs_is_stopped() {
        let e = run("sleep 5", Duration::from_millis(100)).unwrap_err();
        assert!(e.contains("longer than"), "{e}");
    }

    #[test]
    fn a_command_runs_once() {
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("count");
        let command = format!("echo x >> {0}; printf k", count.display());
        assert_eq!(key(&command).unwrap(), "k");
        assert_eq!(key(&command).unwrap(), "k");
        assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 1);
    }
}
