//! Pictures in the composer: pasted from the clipboard, copied files pasted from Finder or dropped on the window, or
//! picked with the `+` button. They show as thumbnails above the text and go out with the next message as image
//! blocks of its prompt.
//!
//! A message sent while its chat's session is still on its way waits for it; its pictures wait beside it in
//! [`State::out`] rather than in the message, and go back to the composer with it when no session comes.

use std::path::{Path, PathBuf};

use base64::Engine;
use opencode_kit::model::Attachment;
use rune::{El, FileDialogOptions, Tx};
use serde_json::{Value, json};
use session_view::composer::attachments as kit;

use crate::host::Host;

#[derive(Default)]
pub struct State {
    /// The pictures in the composer, in the order they were added.
    pub files: Vec<Attachment>,
    /// The pictures of the message sent last, until it goes out in a prompt.
    pub out: Vec<Attachment>,
    /// A drag from the file manager carrying files for the composer is over the window.
    pub dropping: bool,
    /// A drag from the file manager is over the composer itself, which takes folders too.
    pub over_composer: bool,
}

/// Whether the chat's agent takes pictures in a prompt. One that has not described itself yet is taken to: Codezal's
/// own does, and another's prompt says so when it does not.
fn taken(s: &Host) -> bool {
    s.peer().is_none_or(|p| p.images)
}

/// Adds a picture to the composer, unless the chat's agent takes none, which the composer then says. Either way the
/// paste is taken, so it is not typed as text.
pub fn add(s: &mut Host, a: Attachment) -> bool {
    if !taken(s) {
        s.choices.error = Some(crate::words::no_images().to_owned());
        return true;
    }
    s.choices.error = None;
    kit::push_unique(&mut s.attach.files, a);
    true
}

/// Files copied in Finder and pasted: a picture is attached, any other file's path is typed, for the agent to read.
pub fn paste_files(s: &mut Host, paths: &[PathBuf]) -> bool {
    let mut typed = Vec::new();
    for path in paths {
        if is_picture(path) {
            match kit::from_path(path) {
                Ok(a) => {
                    add(s, a);
                }
                Err(why) => s.choices.error = Some(why),
            }
        } else {
            typed.push(path.display().to_string());
        }
    }
    if !typed.is_empty() {
        s.edit.insert(&typed.join(" "));
    }
    true
}

/// Whether a drag of files from the file manager goes to the composer: one is shown, not hidden by a panel filling
/// the window.
pub fn takes_drop(s: &Host, paths: &[PathBuf]) -> bool {
    !paths.is_empty() && !(s.panel.open && s.panel.full)
}

/// Files dropped on the window go to the composer as a paste of them does: a picture is attached, any other file's
/// path is typed.
pub fn dropped(s: &mut Host, paths: &[PathBuf], tx: &mut Tx) {
    s.attach.dropping = false;
    s.attach.over_composer = false;
    s.sidebar.dropping = false;
    paste_files(s, paths);
    s.edit.focused = true;
    tx.instant();
}

/// Makes the composer take a drag from the file manager of anything: a picture is attached, any other file's path
/// and a folder's are typed. Elsewhere on the window a folder becomes a project, but one let go on the composer is
/// meant for the message.
pub fn drop_target(composer: El) -> El {
    composer
        .on_drop_files(|s: &mut Host, paths, tx: &mut Tx| dropped(s, paths, tx))
        .accepts_drag(|s: &Host, paths| takes_drop(s, paths))
        .on_drop_hover(|s: &mut Host, over, tx: &mut Tx| {
            if s.attach.over_composer != over {
                s.attach.over_composer = over;
                tx.instant();
            }
        })
}

/// The words over the window while files for the composer are dragged over it.
pub fn drop_words() -> &'static str {
    crate::words::pick("Mesaja eklemek için bırak", "Drop to add to the message")
}

fn is_picture(path: &Path) -> bool {
    kit::native_mime(path).is_some_and(|m| m.starts_with("image/"))
}

/// The `+` button: the system's file picker, for one or more pictures.
pub fn pick(tx: &mut Tx) {
    let options = FileDialogOptions {
        title: crate::words::pick_images().into(),
        ..Default::default()
    }
    .filter(
        crate::words::images(),
        &["png", "jpg", "jpeg", "gif", "webp"],
    );
    tx.open_files(options, |s: &mut Host, answer, tx: &mut Tx| match answer {
        Ok(Some(paths)) => {
            paste_files(s, &paths);
            s.edit.focused = true;
            tx.instant();
        }
        Ok(None) => {}
        Err(e) => s.choices.error = Some(e.to_string()),
    });
}

/// Takes the composer's pictures for the message being sent, and the line naming them that goes after its words,
/// so the timeline shows that the message had them and the model can tell them apart.
pub fn take(s: &mut Host) -> Option<String> {
    if s.attach.files.is_empty() {
        return None;
    }
    s.attach.out = std::mem::take(&mut s.attach.files);
    Some(labels(s.attach.out.len()))
}

fn labels(n: usize) -> String {
    (1..=n)
        .map(|i| format!("[Image #{i}]"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A message's words without the line naming its pictures: the timeline shows the pictures themselves.
pub fn without_labels(text: &str) -> &str {
    let (head, last) = match text.rsplit_once("\n\n") {
        Some((head, last)) => (head, last),
        None => ("", text),
    };
    if only_labels(last) { head } else { text }
}

/// Whether `line` is one or more `[Image #n]`, and nothing else.
fn only_labels(line: &str) -> bool {
    let mut rest = line.trim();
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let Some(after) = rest.strip_prefix("[Image #") else {
            return false;
        };
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let Some(next) = after[digits..].strip_prefix(']').filter(|_| digits > 0) else {
            return false;
        };
        rest = next.trim_start();
    }
    true
}

/// A picture an agent replays from a stored prompt, as the timeline shows one.
pub fn replayed(data: &str, mime: &str, n: usize) -> Option<Attachment> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let ext = mime.strip_prefix("image/").unwrap_or("png");
    Some(Attachment {
        mime: mime.to_owned(),
        name: format!("image-{n}.{ext}"),
        bytes: bytes.into(),
        media: None,
    })
}

/// The words typed and the line naming the pictures, as one message.
pub fn joined(typed: &str, labels: Option<String>) -> String {
    match labels {
        None => typed.to_owned(),
        Some(l) if typed.is_empty() => l,
        Some(l) => format!("{typed}\n\n{l}"),
    }
}

/// The pictures of a message that is going out now.
pub fn sending(s: &mut Host) -> Vec<Attachment> {
    std::mem::take(&mut s.attach.out)
}

/// The pictures of a message given back to the composer go back with it.
pub fn give_back(s: &mut Host) {
    for a in std::mem::take(&mut s.attach.out) {
        kit::push_unique(&mut s.attach.files, a);
    }
}

/// A prompt of `text` and `images`, as ACP's content blocks.
pub fn prompt(text: &str, images: &[Attachment]) -> Vec<Value> {
    let mut blocks = vec![json!({ "type": "text", "text": text })];
    for a in images {
        blocks.push(json!({
            "type": "image",
            "mimeType": a.mime,
            "data": base64::engine::general_purpose::STANDARD.encode(&a.bytes),
        }));
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(name: &str, bytes: &[u8]) -> Attachment {
        Attachment {
            mime: "image/png".into(),
            name: name.into(),
            bytes: bytes.into(),
            media: None,
        }
    }

    #[test]
    fn a_prompt_carries_its_pictures_after_its_words() {
        let blocks = prompt("look", &[picture("a.png", b"hi")]);
        assert_eq!(blocks[0], json!({ "type": "text", "text": "look" }));
        assert_eq!(
            blocks[1],
            json!({ "type": "image", "mimeType": "image/png", "data": "aGk=" })
        );
    }

    #[test]
    fn a_message_names_its_pictures_after_its_words_or_alone() {
        assert_eq!(
            joined("look", Some(labels(2))),
            "look\n\n[Image #1] [Image #2]"
        );
        assert_eq!(joined("", Some(labels(1))), "[Image #1]");
        assert_eq!(joined("look", None), "look");
    }

    #[test]
    fn the_timeline_shows_a_message_without_the_line_naming_its_pictures() {
        assert_eq!(without_labels("look\n\n[Image #1] [Image #2]"), "look");
        assert_eq!(without_labels("[Image #1]"), "");
        assert_eq!(without_labels("look"), "look");
        assert_eq!(without_labels("see [Image #1]"), "see [Image #1]");
        assert_eq!(
            without_labels("a\n\nb\n\n[Image #x]"),
            "a\n\nb\n\n[Image #x]"
        );
    }

    #[test]
    fn a_dropped_file_that_is_no_picture_is_typed_for_the_agent_to_read() {
        let mut s = Host::for_test(".");
        let paths = [PathBuf::from("/Users/me/Documents/Mailcraft.dmg")];
        assert!(takes_drop(&s, &paths));
        paste_files(&mut s, &paths);
        assert_eq!(s.edit.text, "/Users/me/Documents/Mailcraft.dmg");
        assert!(s.attach.files.is_empty());
        // A panel filling the window hides the composer.
        s.panel.open = true;
        s.panel.full = true;
        assert!(!takes_drop(&s, &paths));
        assert!(!takes_drop(&Host::for_test("."), &[]));
    }

    #[test]
    fn a_folder_let_go_on_the_composer_is_typed_and_not_made_a_project() {
        let dir = std::env::temp_dir();
        let mut s = Host::for_test(".");
        let paths = [dir.clone()];
        assert!(takes_drop(&s, &paths));
        paste_files(&mut s, &paths);
        assert_eq!(s.edit.text, dir.display().to_string());
        assert!(s.attach.files.is_empty());
    }

    #[test]
    fn pictures_of_a_message_sent_wait_for_it_and_go_back_with_it() {
        let mut s = Host::for_test(".");
        s.attach.files.push(picture("a.png", b"a"));
        assert_eq!(take(&mut s).as_deref(), Some("[Image #1]"));
        assert!(s.attach.files.is_empty());
        give_back(&mut s);
        assert_eq!(s.attach.files.len(), 1);
        take(&mut s);
        assert_eq!(sending(&mut s).len(), 1);
        assert!(s.attach.out.is_empty());
    }
}
