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
///
/// Inside tmux, OSC 52 from a program is dropped unless tmux's `set-clipboard` is `on`, and it is `external` unless
/// changed. tmux is given the text itself instead: `load-buffer -w` keeps it as tmux's paste buffer and sends it on
/// to the terminal's clipboard.
pub fn copy(text: &str) {
    if std::env::var_os("SSH_TTY").is_none() && native(text) {
        return;
    }
    if std::env::var_os("TMUX").is_some() && run("tmux", &["load-buffer", "-w", "-"], text) {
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
    let seq = osc52_sequence(text, std::env::var_os("STY").is_some());
    let mut out = std::io::stdout();
    let _ = out.write_all(seq.as_bytes());
    let _ = out.flush();
}

/// The sequence that sets the clipboard. GNU screen (which sets `STY`) passes it to the terminal only wrapped in
/// a device control string of its own.
fn osc52_sequence(text: &str, screen: bool) -> String {
    let seq = format!(
        "\x1b]52;c;{}\x07",
        base64::engine::general_purpose::STANDARD.encode(text)
    );
    if screen {
        format!("\x1bP{seq}\x1b\\")
    } else {
        seq
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_gets_the_clipboard_sequence_wrapped() {
        assert_eq!(osc52_sequence("hi", false), "\x1b]52;c;aGk=\x07");
        assert_eq!(osc52_sequence("hi", true), "\x1bP\x1b]52;c;aGk=\x07\x1b\\");
    }
}
