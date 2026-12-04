//! Copying selected text to the system clipboard.

use std::io::Write;
use std::process::{Command, Stdio};

use base64::Engine;

/// Puts `text` on the clipboard. The TUI captures the mouse for the wheel, so the terminal's own selection is
/// off and the TUI copies what you drag over itself.
///
/// The platform's clipboard command is tried first, since not every terminal honours OSC 52. Over ssh that
/// command would fill the remote machine's clipboard, so there OSC 52 goes first: the terminal on your side
/// reads it.
pub fn copy(text: &str) {
    if std::env::var_os("SSH_TTY").is_none() && native(text) {
        return;
    }
    osc52(text);
}

fn native(text: &str) -> bool {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(windows) {
        &[("clip", &[])]
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])]
    } else {
        &[
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };
    candidates.iter().any(|(cmd, args)| run(cmd, args, text))
}

fn run(cmd: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let wrote = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    child.wait().is_ok_and(|s| s.success()) && wrote
}

fn osc52(text: &str) {
    let mut out = std::io::stdout();
    let _ = write!(
        out,
        "\x1b]52;c;{}\x07",
        base64::engine::general_purpose::STANDARD.encode(text)
    );
    let _ = out.flush();
}
