//! One shell on a pseudo-terminal: the child process, its screen as a terminal would keep it, and a thread that
//! reads what the shell writes into that screen, whether or not the tab shows.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use rune::Waker;

/// Lines kept above the screen.
const SCROLLBACK: usize = 5000;

pub struct Shell {
    pub screen: Arc<Mutex<vt100::Parser>>,
    /// Set by the reader when the screen changed; the window clears it when it draws.
    dirty: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    pub size: (u16, u16),
}

/// The shell to run, as a login shell: the person's own, or the system's when nothing names one (a window started
/// with a cleared environment).
#[cfg(unix)]
fn shell() -> CommandBuilder {
    let path = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| crate::launch::default_shell().to_owned());
    let mut cmd = CommandBuilder::new(path);
    cmd.arg("-l");
    cmd
}

/// The shell to run on Windows, which has no login shell: PowerShell 7 where it is installed, else the Windows
/// PowerShell every Windows has. The pseudo-terminal is ConPTY.
#[cfg(windows)]
fn shell() -> CommandBuilder {
    let pwsh = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("pwsh.exe").is_file()));
    let mut cmd = CommandBuilder::new(if pwsh { "pwsh.exe" } else { "powershell.exe" });
    cmd.arg("-NoLogo");
    cmd
}

fn nonzero(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

impl Shell {
    /// Starts a login shell in `cwd` on a terminal `rows` by `cols`; `wake` is called once for each batch of
    /// output the window has not drawn yet, and when the shell ends.
    pub fn start(
        cwd: &str,
        (rows, cols): (u16, u16),
        wake: Option<Waker>,
    ) -> Result<Shell, String> {
        let size = PtySize {
            rows: rows.max(1),
            cols: cols.max(1),
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system()
            .openpty(size)
            .map_err(|e| e.to_string())?;
        let mut cmd = shell();
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        // The shell holds the other end now; keeping it here too would hide its exit from the reader.
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let screen = Arc::new(Mutex::new(vt100::Parser::new(
            nonzero(rows),
            nonzero(cols),
            SCROLLBACK,
        )));
        let dirty = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));
        {
            let (screen, dirty, exited) = (screen.clone(), dirty.clone(), exited.clone());
            std::thread::spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            // A read never reports more than the buffer holds; stop reading if it ever does.
                            let Some(chunk) = buf.get(..n) else { break };
                            if let Ok(mut s) = screen.lock() {
                                s.process(chunk);
                            }
                            // One wake until the window draws, however fast the shell writes.
                            if !dirty.swap(true, Ordering::AcqRel)
                                && let Some(w) = &wake
                            {
                                w();
                            }
                        }
                    }
                }
                exited.store(true, Ordering::Release);
                dirty.store(true, Ordering::Release);
                if let Some(w) = &wake {
                    w();
                }
            });
        }
        Ok(Shell {
            screen,
            dirty,
            exited,
            writer,
            master: pair.master,
            child,
            size: (rows, cols),
        })
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if self.writer.write_all(bytes).is_ok() {
            let _ = self.writer.flush();
        }
    }

    /// Fits the terminal to `rows` by `cols`; the shell is told, and redraws what it shows.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(1), cols.max(1));
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        if let Ok(mut s) = self.screen.lock() {
            s.screen_mut().set_size(nonzero(rows), nonzero(cols));
        }
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// Whether the screen changed since the last call.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    /// Empties the screen and what scrolled off it, keeping the shell; it is asked to draw its prompt again.
    pub fn clear(&mut self) {
        if let Ok(mut s) = self.screen.lock() {
            s.process(b"\x1b[H\x1b[2J\x1b[3J");
            s.screen_mut().set_scrollback(0);
        }
        self.dirty.store(true, Ordering::Release);
        // Ctrl+L: the shell redraws its prompt on the empty screen.
        self.write(b"\x0c");
    }
}

impl Drop for Shell {
    /// A closed tab takes its shell, and what runs in it, along.
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

// Drives the shell with POSIX commands (printf, stty), which PowerShell does not have.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_runs_in_the_folder_and_comes_back_on_the_screen() {
        let dir = std::env::temp_dir();
        let mut sh = Shell::start(dir.to_str().unwrap(), (24, 80), None).expect("a shell");
        sh.write(b"printf 'ok-%s\\n' 42; stty size\r");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut seen = String::new();
        while std::time::Instant::now() < deadline {
            seen = sh.screen.lock().unwrap().screen().contents();
            if seen.contains("ok-42") && seen.contains("24 80") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(seen.contains("ok-42"), "{seen}");
        assert!(seen.contains("24 80"), "{seen}");
        sh.resize(30, 100);
        sh.write(b"stty size\r");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            seen = sh.screen.lock().unwrap().screen().contents();
            if seen.contains("30 100") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(seen.contains("30 100"), "{seen}");
    }
}
