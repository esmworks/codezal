//! Pictures in the input, shown as labels such as `[Image #1]`. One comes from the clipboard with Ctrl+V, or from
//! a picture file whose path is pasted or dragged onto the terminal. A message is sent with its labels as typed,
//! so the model can tell the pictures apart, and with the picture of each label it holds.
//!
//! Labels count up through the whole run rather than per message: a message put back in the input (stopped,
//! refused, or brought back with ↑) still has its pictures, and two such messages cannot both hold an
//! `[Image #1]`. They also go on from the highest label in the messages typed before, so a message of an earlier
//! run brought back with ↑ does not name a picture of this one. The newest [`KEPT`] pictures are kept; an older
//! label is sent as the text it is.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use base64::Engine;
use codezal_protocol::ContentBlock;

/// How many pictures are kept for the labels in the input and in messages typed before.
const KEPT: usize = 20;
/// The largest picture file taken. The agent sends a smaller copy of a large one; this only keeps a mistaken
/// paste of a huge file from being read.
const MOST_FILE_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Default)]
pub struct Images {
    /// Each label, the picture's type and its bytes in base64; oldest first.
    items: Vec<(String, String, String)>,
    count: usize,
}

impl Images {
    /// Labels that go on after the highest one in `earlier`.
    pub fn after<'a>(earlier: impl IntoIterator<Item = &'a str>) -> Images {
        let count = earlier
            .into_iter()
            .flat_map(|text| text.split("[Image #").skip(1))
            .filter_map(|rest| rest.split_once(']')?.0.parse::<usize>().ok())
            .max()
            .unwrap_or(0);
        Images {
            items: Vec::new(),
            count,
        }
    }

    /// Keeps a picture and gives the label to put in the input for it.
    pub fn add(&mut self, mime: String, data: String) -> String {
        self.count += 1;
        let label = format!("[Image #{}]", self.count);
        self.items.push((label.clone(), mime, data));
        if self.items.len() > KEPT {
            self.items.remove(0);
        }
        label
    }

    /// The pictures whose labels are in `text`, in the order the labels are.
    pub fn blocks(&self, text: &str) -> Vec<ContentBlock> {
        let mut found: Vec<(usize, &(String, String, String))> = self
            .items
            .iter()
            .filter_map(|item| Some((text.find(item.0.as_str())?, item)))
            .collect();
        found.sort_by_key(|(at, _)| *at);
        found
            .into_iter()
            .map(|(_, (_, mime, data))| ContentBlock::Image {
                data: data.clone(),
                mime_type: mime.clone(),
                uri: None,
            })
            .collect()
    }

    /// The label that `before` (the input up to the cursor) ends with: Backspace takes it whole.
    pub fn ending(&self, before: &str) -> Option<&str> {
        self.items
            .iter()
            .map(|(label, ..)| label.as_str())
            .find(|label| before.ends_with(label))
    }

    /// The label that `after` (the input from the cursor on) starts with: Delete takes it whole.
    pub fn starting(&self, after: &str) -> Option<&str> {
        self.items
            .iter()
            .map(|(label, ..)| label.as_str())
            .find(|label| after.starts_with(label))
    }
}

/// The picture file that pasted text names, if it names one: a path as a terminal puts it when a file is dragged
/// onto it, with `\` before spaces, in quotes, or as a `file://` address.
pub fn pasted_file(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    if text.is_empty() || text.contains('\n') {
        return None;
    }
    let unquoted = ['\'', '"']
        .iter()
        .find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q))
        .map(str::to_string)
        .unwrap_or_else(|| {
            // On Windows a `\` is a path's own separator.
            if cfg!(windows) {
                text.to_string()
            } else {
                unescape(text)
            }
        });
    let path = match unquoted.strip_prefix("file://") {
        Some(rest) => percent_decoded(rest),
        None => unquoted,
    };
    let path = match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map(|h| Path::new(&h).join(rest))?,
        None => PathBuf::from(path),
    };
    let picture = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["png", "jpg", "jpeg", "gif", "webp"].contains(&e.to_ascii_lowercase().as_str())
    });
    (picture && path.is_absolute() && path.is_file()).then_some(path)
}

/// A shell-escaped path with its `\` taken out.
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (byte, hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A picture file's type and its bytes in base64.
pub fn read_file(path: &Path) -> Result<(String, String), String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MOST_FILE_BYTES {
        return Err(format!("it is {} MB", size / 1024 / 1024));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mime = picture_type(&bytes).ok_or("it is not a PNG, JPEG, GIF or WebP picture")?;
    Ok((
        mime.to_string(),
        base64::engine::general_purpose::STANDARD.encode(bytes),
    ))
}

/// The picture type of a file's contents, from its first bytes.
fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()) {
        Some("image/webp")
    } else {
        None
    }
}

/// What Ctrl+V found on the clipboard.
pub enum Clip {
    /// A picture, as PNG in base64.
    Picture(String),
    Text(String),
    Nothing,
}

/// The clipboard's picture, or its text when it holds no picture.
pub fn from_clipboard() -> Result<Clip, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    match clipboard.get_image() {
        Ok(picture) => {
            let rgba = image::RgbaImage::from_raw(
                picture.width as u32,
                picture.height as u32,
                picture.bytes.into_owned(),
            )
            .ok_or("the clipboard's picture has the wrong size")?;
            let mut png = Vec::new();
            image::DynamicImage::ImageRgba8(rgba)
                .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|e| e.to_string())?;
            Ok(Clip::Picture(
                base64::engine::general_purpose::STANDARD.encode(png),
            ))
        }
        Err(arboard::Error::ContentNotAvailable) => match clipboard.get_text() {
            Ok(text) if !text.is_empty() => Ok(Clip::Text(text)),
            _ => Ok(Clip::Nothing),
        },
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_count_through_the_run_and_carry_their_pictures() {
        let mut p = Images::default();
        let a = p.add("image/png".into(), "AAAA".into());
        let b = p.add("image/jpeg".into(), "BBBB".into());
        assert_eq!((a.as_str(), b.as_str()), ("[Image #1]", "[Image #2]"));
        let blocks = p.blocks(&format!("compare {b} with {a}, not [Image #9]"));
        let types: Vec<&str> = blocks
            .iter()
            .map(|b| match b {
                ContentBlock::Image { mime_type, .. } => mime_type.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(types, ["image/jpeg", "image/png"]);
        assert!(p.blocks("[Image #1 ]").is_empty(), "a changed label");
        assert_eq!(p.ending(&format!("see {a}")), Some(a.as_str()));
        assert_eq!(p.starting(&format!("{b}!")), Some(b.as_str()));
    }

    #[test]
    fn labels_go_on_after_those_of_earlier_messages() {
        let mut p = Images::after(["see [Image #3] and [Image #12]", "[Image #x] [Image #"]);
        assert_eq!(p.add("image/png".into(), "AAAA".into()), "[Image #13]");
        // A message of an earlier run that names a picture by a label of its own attaches nothing.
        assert!(p.blocks("see [Image #3]").is_empty());
        assert_eq!(
            Images::after([]).add("image/png".into(), "A".into()),
            "[Image #1]"
        );
    }

    #[test]
    fn only_the_newest_pictures_are_kept() {
        let mut p = Images::default();
        for _ in 0..KEPT + 1 {
            p.add("image/png".into(), "AAAA".into());
        }
        assert!(p.blocks("[Image #1]").is_empty());
        assert_eq!(p.blocks("[Image #2]").len(), 1);
    }

    #[test]
    #[cfg_attr(
        windows,
        ignore = "the forms checked (spaces escaped with \\, file:// addresses of /paths) are how Unix terminals write a dropped file"
    )]
    fn a_dragged_picture_file_is_found_however_the_terminal_writes_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("my shots");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a b.PNG");
        std::fs::write(&file, b"\x89PNG\r\n\x1a\nrest").unwrap();
        let plain = file.display().to_string();
        let escaped = plain.replace(' ', "\\ ");
        let address = format!("file://{}", plain.replace(' ', "%20"));
        for pasted in [
            escaped.clone(),
            format!("'{plain}'"),
            format!("\"{plain}\" "),
            address,
        ] {
            assert_eq!(
                pasted_file(&pasted).as_deref(),
                Some(file.as_path()),
                "{pasted}"
            );
        }
        assert_eq!(pasted_file(&plain.replace(".PNG", ".txt")), None);
        assert_eq!(pasted_file("a.png"), None, "not a whole path");
        assert_eq!(pasted_file(&format!("{escaped}\nmore")), None);
        assert_eq!(read_file(&file).unwrap().0, "image/png");
        let text = dir.join("not.png");
        std::fs::write(&text, "hello").unwrap();
        assert!(read_file(&text).is_err());
    }
}
