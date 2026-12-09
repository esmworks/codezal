//! PDFs the model reads whole ([`Part::Document`]): how large one may be, how many pages it has, and which of
//! the history's PDFs a request carries. A request a provider refuses for its PDFs fails again with every later
//! one, since the PDFs stay in the history, so what is sent is kept within what providers take.

use crate::history::{Item, Part};

pub const PDF_MIME: &str = "application/pdf";

/// Largest PDF that is read or attached. Providers take more, but every page goes to the model as text and as a
/// picture, and the PDF is sent again with every later request until compaction drops it.
pub const MAX_PDF_BYTES: u64 = 10 * 1024 * 1024;

/// Most pages of PDFs one request carries, and so one PDF may have: what Anthropic takes when the model's context
/// window is under a million tokens.
pub const MAX_PDF_PAGES: usize = 100;

/// Most bytes of PDFs one request carries, under the 32 MB some Anthropic platforms take for a whole request and
/// the 50 MB OpenAI takes for its files.
const MAX_REQUEST_PDF_BYTES: usize = 3 * MAX_PDF_BYTES as usize;

/// A PDF's pages, counted by its page objects. A PDF that keeps them in compressed object streams shows none;
/// then the largest page count it names is taken, and failing that a page for each 50 KB. Always at least one.
pub fn pdf_pages(bytes: &[u8]) -> usize {
    let objects = marks(bytes, b"/Type")
        .filter(|&at| {
            let rest = skip_space(bytes, at);
            rest.starts_with(b"/Page") && !rest.get(5).is_some_and(u8::is_ascii_alphanumeric)
        })
        .count();
    if objects > 0 {
        return objects;
    }
    let counted = marks(bytes, b"/Count")
        .filter_map(|at| {
            let rest = skip_space(bytes, at);
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            std::str::from_utf8(rest.get(..digits)?)
                .ok()?
                .parse::<usize>()
                .ok()
        })
        .max();
    counted
        .filter(|&n| n > 0)
        .unwrap_or(bytes.len() / 50_000 + 1)
}

/// Where each `mark` in `bytes` ends.
fn marks<'a>(bytes: &'a [u8], mark: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    bytes
        .windows(mark.len())
        .enumerate()
        .filter(move |(_, w)| *w == mark)
        .map(move |(i, _)| i + mark.len())
}

/// `bytes` from `at` on, past any white space.
fn skip_space(bytes: &[u8], at: usize) -> &[u8] {
    let rest = bytes.get(at..).unwrap_or_default();
    let space = rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
    rest.get(space..).unwrap_or_default()
}

/// Why a PDF of the history is not sent.
#[derive(Clone, Copy)]
enum Left {
    /// The model takes no PDFs.
    NotTaken,
    /// The PDFs after it already fill what one request carries.
    NoRoom,
}

fn note(name: &str, why: Left) -> String {
    match why {
        Left::NotTaken => format!(
            "[The PDF {name} is not shown: this model is not set up to read PDFs (pdfInput in the config).]"
        ),
        Left::NoRoom => format!(
            "[The PDF {name} is not sent again: with the PDFs after it, the request would pass the {MAX_PDF_PAGES} \
             pages or {} MB of PDFs providers take at once. Read it again to see it.]",
            MAX_REQUEST_PDF_BYTES / (1024 * 1024)
        ),
    }
}

/// Keeps the newest PDFs of `items` that fit in one request and puts a note in place of the rest; a note in place
/// of every one when the model takes none (`takes_pdf` false), as after a switch to such a model.
pub fn fit_documents(items: &mut [Item], takes_pdf: bool) {
    let (mut pages, mut bytes) = (0usize, 0usize);
    let mut left = |p: &Part| -> Option<String> {
        let Part::Document {
            data,
            name,
            pages: n,
            ..
        } = p
        else {
            return None;
        };
        if !takes_pdf {
            return Some(note(name, Left::NotTaken));
        }
        let (n, size) = ((*n).max(1), data.len() / 4 * 3);
        if pages + n > MAX_PDF_PAGES || bytes + size > MAX_REQUEST_PDF_BYTES {
            return Some(note(name, Left::NoRoom));
        }
        pages += n;
        bytes += size;
        None
    };
    for item in items.iter_mut().rev() {
        match item {
            Item::User { content, .. } => {
                for p in content.iter_mut().rev() {
                    if let Some(text) = left(p) {
                        *p = Part::Text { text };
                    }
                }
            }
            Item::ToolResult { output, images, .. } => {
                let mut notes = Vec::new();
                images.reverse();
                images.retain(|p| match left(p) {
                    Some(text) => {
                        notes.push(text);
                        false
                    }
                    None => true,
                });
                images.reverse();
                for text in notes.iter().rev() {
                    output.push('\n');
                    output.push_str(text);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(name: &str, pages: usize) -> Part {
        Part::Document {
            mime_type: PDF_MIME.into(),
            data: "JVBERi0=".into(),
            name: name.into(),
            pages,
        }
    }

    fn user(parts: Vec<Part>) -> Item {
        Item::User {
            content: parts,
            checkpoint: None,
        }
    }

    fn result(images: Vec<Part>) -> Item {
        Item::ToolResult {
            call_id: "c".into(),
            output: "Read PDF file".into(),
            is_error: false,
            images,
        }
    }

    #[test]
    fn pages_are_counted_by_their_objects_or_the_count_named() {
        let three = b"%PDF-1.4 <</Type /Pages /Count 3>> <</Type /Page>> <</Type/Page>> <</Type\n/Page/P 1>>";
        assert_eq!(pdf_pages(three), 3);
        assert_eq!(
            pdf_pages(b"%PDF-1.5 <</Type/ObjStm>> <</Count 0>> <</Count 12>>"),
            12
        );
        assert_eq!(pdf_pages(&[b'x'; 120_000]), 3);
    }

    #[test]
    fn a_model_that_takes_no_pdfs_gets_notes_in_their_place() {
        let mut items = vec![
            user(vec![
                Part::Text {
                    text: "read".into(),
                },
                pdf("spec.pdf", 2),
            ]),
            result(vec![pdf("a.pdf", 1)]),
        ];
        fit_documents(&mut items, false);
        let Item::User { content, .. } = &items[0] else {
            panic!()
        };
        assert!(
            matches!(&content[1], Part::Text { text } if text.contains("spec.pdf is not shown"))
        );
        let Item::ToolResult { output, images, .. } = &items[1] else {
            panic!()
        };
        assert!(images.is_empty() && output.contains("a.pdf is not shown"));
    }

    #[test]
    fn the_newest_pdfs_that_fit_in_a_request_are_kept() {
        let mut items = vec![
            user(vec![pdf("old.pdf", 60)]),
            result(vec![pdf("mid.pdf", 30)]),
            result(vec![pdf("new.pdf", 60)]),
        ];
        fit_documents(&mut items, true);
        assert!(matches!(&items[0], Item::User { content, .. }
            if matches!(&content[0], Part::Text { text } if text.contains("old.pdf is not sent again"))));
        assert!(matches!(&items[1], Item::ToolResult { images, .. } if images.len() == 1));
        assert!(matches!(&items[2], Item::ToolResult { images, .. } if images.len() == 1));
    }

    #[test]
    fn a_document_keeps_its_name_and_pages_through_storage() {
        let back: Part =
            serde_json::from_str(&serde_json::to_string(&pdf("x.pdf", 4)).unwrap()).unwrap();
        assert_eq!(back, pdf("x.pdf", 4));
    }
}
