//! Ctrl+G: writing the message in the user's own editor (`$VISUAL`, then `$EDITOR`), as shells and git do. The
//! terminal is handed over while it runs and taken back after; the key reader is paused meanwhile, or it would
//! take the editor's keys.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ratatui::crossterm::event;

/// Lets the main loop stop the key reader while another program has the terminal.
#[derive(Default)]
pub struct Gate {
    paused: AtomicBool,
    /// Set by the reader once it has seen the pause and reads no more.
    idle: AtomicBool,
}

impl Gate {
    /// Reads terminal events into `send` until it fails, waiting while paused.
    pub fn read(self: Arc<Self>, send: impl Fn(event::Event) -> bool) {
        loop {
            if self.paused.load(Ordering::SeqCst) {
                self.idle.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            self.idle.store(false, Ordering::SeqCst);
            match event::poll(Duration::from_millis(50)) {
                Ok(true) => match event::read() {
                    Ok(ev) => {
                        if !send(ev) {
                            return;
                        }
                    }
                    Err(_) => return,
                },
                Ok(false) => {}
                Err(_) => return,
            }
        }
    }

    /// Stops the reader and waits until it has stopped.
    pub async fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        for _ in 0..100 {
            if self.idle.load(Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }
}

/// The editor to run: `$VISUAL`, then `$EDITOR`, else the one every system has.
fn editor() -> String {
    ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|e| !e.trim().is_empty()))
        .unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.into())
}

/// Has the user's editor change `text`, and gives what it was saved as, without the newline editors add at the
/// end. The editor is a command line, so `code --wait` works; the file is given after it.
pub fn edit(text: &str) -> Result<String, String> {
    use std::sync::atomic::AtomicUsize;
    static N: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "codezal-message-{}-{}.md",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let editor = editor();
    let status = if cfg!(windows) {
        std::process::Command::new("cmd")
            .arg("/C")
            .arg(format!("{editor} \"{}\"", path.display()))
            .status()
    } else {
        // The shell splits the editor's words; the file goes as one argument whatever its name.
        std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("{editor} \"$1\""))
            .arg("sh")
            .arg(&path)
            .status()
    };
    let read = std::fs::read_to_string(&path);
    let _ = std::fs::remove_file(&path);
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => return Err(format!("{editor} ended with {s}; the message is as it was")),
        Err(e) => return Err(format!("cannot run {editor}: {e}")),
    }
    let text = read.map_err(|e| format!("cannot read the message back: {e}"))?;
    Ok(text.trim_end_matches(['\n', '\r']).to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_editor_changes_the_message() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("ed");
        std::fs::write(&script, "#!/bin/sh\nprintf ' and more\\n' >> \"$1\"\n").unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        // The only test here that sets the variable, so no other reads it meanwhile.
        unsafe { std::env::set_var("VISUAL", script.display().to_string()) };
        assert_eq!(edit("first").unwrap(), "first and more");
        unsafe { std::env::set_var("VISUAL", "false") };
        assert!(edit("kept").unwrap_err().contains("as it was"));
        unsafe { std::env::remove_var("VISUAL") };
    }
}
