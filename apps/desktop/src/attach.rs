//! Pictures, files and folders in the composer: pasted from the clipboard, copied files pasted from Finder or dropped
//! on the window, or picked with the `+` button. They show above the text (a picture as its thumbnail, a file or
//! folder as a card with its name) and go out with the next message: a picture as an image block of its prompt, a
//! file's or folder's path as a line of its text, for the agent to read.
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
    /// The files and folders in the composer that are no pictures, in the order they were added.
    pub paths: Vec<Linked>,
    /// The pictures of the message sent last, until it goes out in a prompt.
    pub out: Vec<Attachment>,
    /// A drag from the file manager carrying files for the composer is over the window.
    pub dropping: bool,
    /// A drag from the file manager is over the composer itself, which takes folders too.
    pub over_composer: bool,
}

/// A file or folder in the composer, which goes out as its path.
#[derive(Clone, Debug, PartialEq)]
pub struct Linked {
    pub path: PathBuf,
    /// Told when it was added, so drawing the composer reads no disk.
    pub folder: bool,
}

impl Linked {
    pub fn new(path: PathBuf) -> Linked {
        let folder = path.is_dir();
        Linked { path, folder }
    }

    /// The last part of its path, as its card names it.
    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }
}

/// Whether the composer holds a picture, file or folder, which makes a message of it without words.
pub fn holds(s: &Host) -> bool {
    !s.attach.files.is_empty() || !s.attach.paths.is_empty()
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
        crate::notify::problem(s, crate::words::no_images(), "");
        return true;
    }
    // A picture from the clipboard is named by how many the composer showed before it, which the composer's own
    // count of them does not tell (see `composer_attachments`).
    let a = match a.name.strip_prefix("pasted-image-") {
        Some(_) => Attachment {
            name: format!("pasted-image-{}.png", s.attach.files.len() + 1),
            ..a
        },
        None => a,
    };
    kit::push_unique(&mut s.attach.files, a);
    true
}

/// Adds a file or folder to the composer, once.
pub fn link(s: &mut Host, path: PathBuf) {
    if !s.attach.paths.iter().any(|l| l.path == path) {
        s.attach.paths.push(Linked::new(path));
    }
}

/// Takes a file or folder out of the composer.
pub fn unlink(s: &mut Host, path: &Path) {
    s.attach.paths.retain(|l| l.path != path);
}

/// Takes a picture out of the composer, by its place among them.
pub fn remove(s: &mut Host, at: usize) {
    if at < s.attach.files.len() {
        s.attach.files.remove(at);
    }
}

/// Files copied in Finder and pasted: a picture is attached as itself, any other file and a folder as its path.
pub fn paste_files(s: &mut Host, paths: &[PathBuf]) -> bool {
    for path in paths {
        if is_picture(path) {
            match kit::from_path(path) {
                Ok(a) => {
                    add(s, a);
                }
                Err(why) => {
                    crate::notify::problem(s, crate::alert::words::cannot_add_picture(), &why)
                }
            }
        } else {
            link(s, path.clone());
        }
    }
    true
}

/// Whether a drag of files from the file manager goes to the composer: one is shown, not hidden by a panel filling
/// the window.
pub fn takes_drop(s: &Host, paths: &[PathBuf]) -> bool {
    !paths.is_empty() && !(s.panel.open && s.panel.full)
}

/// Files dropped on the window go to the composer as a paste of them does.
pub fn dropped(s: &mut Host, paths: &[PathBuf], tx: &mut Tx) {
    s.attach.dropping = false;
    s.attach.over_composer = false;
    s.sidebar.dropping = false;
    paste_files(s, paths);
    s.edit.focused = true;
    tx.instant();
}

/// Makes the composer take a drag from the file manager of anything, a folder too. Elsewhere on the window a folder becomes a project, but one let go on the composer is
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
        Err(e) => {
            crate::notify::problem(s, crate::alert::words::cannot_add_picture(), &e.to_string())
        }
    });
}

/// Takes the composer's files, folders and pictures for the message being sent, and what goes after its words for
/// them: the paths of the files and folders, one a line, for the agent to read, then the line naming the pictures,
/// so the timeline shows that the message had them and the model can tell them apart. That line comes last, where
/// [`without_labels`] finds it.
pub fn take(s: &mut Host) -> Option<String> {
    let paths = std::mem::take(&mut s.attach.paths);
    let lines = (!paths.is_empty()).then(|| {
        paths
            .iter()
            .map(|l| l.path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    });
    let named = (!s.attach.files.is_empty()).then(|| {
        s.attach.out = std::mem::take(&mut s.attach.files);
        labels(s.attach.out.len())
    });
    match (lines, named) {
        (Some(l), Some(n)) => Some(format!("{l}\n\n{n}")),
        (l, n) => l.or(n),
    }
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

/// The words typed and what [`take`] gives for the composer's attachments, as one message.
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
    fn a_dropped_file_that_is_no_picture_waits_above_the_words_as_its_path() {
        let mut s = Host::for_test(".");
        let paths = [PathBuf::from("/Users/me/Documents/Mailcraft.dmg")];
        assert!(takes_drop(&s, &paths));
        paste_files(&mut s, &paths);
        // Dropped twice, it shows once.
        paste_files(&mut s, &paths);
        assert_eq!(s.edit.text, "");
        assert!(s.attach.files.is_empty());
        assert_eq!(s.attach.paths.len(), 1);
        assert_eq!(s.attach.paths[0].name(), "Mailcraft.dmg");
        assert!(!s.attach.paths[0].folder);
        assert!(holds(&s));
        unlink(&mut s, &paths[0]);
        assert!(!holds(&s));
        // A panel filling the window hides the composer.
        s.panel.open = true;
        s.panel.full = true;
        assert!(!takes_drop(&s, &paths));
        assert!(!takes_drop(&Host::for_test("."), &[]));
    }

    #[test]
    fn a_folder_let_go_on_the_composer_waits_for_the_message_and_is_not_made_a_project() {
        let dir = std::env::temp_dir();
        let mut s = Host::for_test(".");
        let paths = [dir.clone()];
        assert!(takes_drop(&s, &paths));
        paste_files(&mut s, &paths);
        assert_eq!(s.edit.text, "");
        assert!(s.attach.files.is_empty());
        assert_eq!(
            s.attach.paths,
            vec![Linked {
                path: dir,
                folder: true
            }]
        );
    }

    #[test]
    fn a_message_carries_its_paths_after_its_words_and_names_its_pictures_last() {
        let mut s = Host::for_test(".");
        link(&mut s, PathBuf::from("/a/one"));
        link(&mut s, PathBuf::from("/a/two.rs"));
        s.attach.files.push(picture("a.png", b"a"));
        let text = joined("look", take(&mut s));
        assert_eq!(text, "look\n\n/a/one\n/a/two.rs\n\n[Image #1]");
        assert!(!holds(&s));
        // The timeline shows the paths, and the pictures themselves instead of their line.
        assert_eq!(without_labels(&text), "look\n\n/a/one\n/a/two.rs");
        link(&mut s, PathBuf::from("/a/one"));
        assert_eq!(joined("", take(&mut s)), "/a/one");
    }

    #[test]
    fn pictures_pasted_from_the_clipboard_are_numbered_by_how_many_came_before() {
        let mut s = Host::for_test(".");
        add(&mut s, picture("pasted-image-1.png", b"a"));
        add(&mut s, picture("pasted-image-1.png", b"b"));
        add(&mut s, picture("shot.png", b"c"));
        let names: Vec<_> = s.attach.files.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            ["pasted-image-1.png", "pasted-image-2.png", "shot.png"]
        );
        remove(&mut s, 1);
        remove(&mut s, 9);
        assert_eq!(s.attach.files.len(), 2);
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
