//! The panel's terminals: each a shell in the window's folder, drawn from the screen its terminal keeps, typed
//! into while it has focus. Several can be open, each a tab of its own.

pub mod keys;
pub mod pty;
pub mod view;

use rune::Waker;

/// A terminal tab: its number, the folder it started in, and its shell, or why it would not start.
pub struct Term {
    pub id: u32,
    pub cwd: String,
    pub shell: Result<pty::Shell, String>,
    /// The terminal has the keyboard; a paste goes to it.
    pub focused: bool,
}

impl Term {
    pub fn start(id: u32, cwd: &str, size: (u16, u16), wake: Option<&Waker>) -> Term {
        Term {
            id,
            cwd: cwd.to_owned(),
            shell: pty::Shell::start(cwd, size, wake.cloned()),
            focused: false,
        }
    }

    /// A new shell in its place, in the folder the first one started in, at the size it had.
    pub fn restart(&mut self, wake: Option<&Waker>) {
        let size = self
            .shell
            .as_ref()
            .map(|s| s.size)
            .unwrap_or(view::FIRST_SIZE);
        // The old shell is stopped before the new one starts.
        self.shell = Err(String::new());
        self.shell = pty::Shell::start(&self.cwd, size, wake.cloned());
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if let Ok(sh) = &mut self.shell {
            sh.write(bytes);
        }
    }

    /// Text pasted in, marked as a paste when the program running asked for that.
    pub fn paste(&mut self, text: &str) {
        let Ok(sh) = &mut self.shell else { return };
        let bracketed = sh.screen.lock().is_ok_and(|s| s.screen().bracketed_paste());
        if bracketed {
            sh.write(b"\x1b[200~");
            sh.write(text.as_bytes());
            sh.write(b"\x1b[201~");
        } else {
            sh.write(text.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
        }
    }
}
