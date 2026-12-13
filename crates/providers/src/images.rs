//! Which of the history's pictures a request carries. Every picture of a session is sent again with every request,
//! and gateways limit a request's size (one measured at 6 MiB), some models the number of pictures; a request
//! refused for its pictures fails again with every later one, since the pictures stay in the history, and the
//! session can go no further. So the newest pictures that fit are sent, and a note stands in for the older ones.

use crate::history::{Item, Part};

/// Most bytes of pictures, as sent (base64), one request carries: room is left under the smallest gateway limit
/// known for the rest of the request.
pub const MAX_REQUEST_IMAGE_BYTES: usize = 4 * 1024 * 1024;

/// Why a picture of the history is not sent.
#[derive(Clone, Copy)]
enum Left {
    /// The pictures after it already fill what one request carries.
    NoRoom,
    /// The model takes no more pictures in one request.
    TooMany(usize),
}

fn note(why: Left) -> String {
    match why {
        Left::NoRoom => format!(
            "[An earlier picture is not sent again: with the pictures after it, the request would pass the {} MB of \
             pictures it can carry. Look at it again to see it.]",
            MAX_REQUEST_IMAGE_BYTES / (1024 * 1024)
        ),
        Left::TooMany(n) => format!(
            "[An earlier picture is not sent again: this model takes at most {n} pictures in one request. Look at it \
             again to see it.]"
        ),
    }
}

/// Keeps the newest pictures of `items` that fit in one request, at most `max_count` when the model has a limit,
/// and puts a note in place of the rest. The pictures of the newest message or tool result that has any are kept
/// whatever their size, within the count: they are what the model is asked about now, and one picture as large as
/// a message may hold already passes the room.
pub fn fit_images(items: &mut [Item], max_count: Option<usize>) {
    let newest = items.iter().rposition(|it| match it {
        Item::User { content, .. } => content.iter().any(|p| matches!(p, Part::Image { .. })),
        Item::ToolResult { images, .. } => images.iter().any(|p| matches!(p, Part::Image { .. })),
        _ => false,
    });
    let (mut count, mut bytes) = (0usize, 0usize);
    let mut left = |p: &Part, current: bool| -> Option<String> {
        let Part::Image { data, .. } = p else {
            return None;
        };
        if let Some(m) = max_count.filter(|m| count >= *m) {
            return Some(note(Left::TooMany(m)));
        }
        if !current && bytes + data.len() > MAX_REQUEST_IMAGE_BYTES {
            return Some(note(Left::NoRoom));
        }
        count += 1;
        bytes += data.len();
        None
    };
    for (at, item) in items.iter_mut().enumerate().rev() {
        let current = Some(at) == newest;
        match item {
            Item::User { content, .. } => {
                for p in content.iter_mut().rev() {
                    if let Some(text) = left(p, current) {
                        *p = Part::Text { text };
                    }
                }
            }
            Item::ToolResult { output, images, .. } => {
                let mut notes = Vec::new();
                images.reverse();
                images.retain(|p| match left(p, current) {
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
#[allow(clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;

    fn image(size: usize) -> Part {
        Part::Image {
            mime_type: "image/png".into(),
            data: "a".repeat(size),
        }
    }

    fn user(parts: Vec<Part>) -> Item {
        Item::User {
            content: parts,
            checkpoint: None,
        }
    }

    fn shot(size: usize) -> Item {
        Item::ToolResult {
            call_id: "c".into(),
            output: "shot".into(),
            is_error: false,
            images: vec![image(size)],
        }
    }

    #[test]
    fn the_newest_pictures_that_fit_are_sent() {
        let mb = 1024 * 1024;
        let mut items = vec![
            user(vec![image(2 * mb)]),
            shot(2 * mb),
            user(vec![image(mb)]),
        ];
        fit_images(&mut items, None);
        let Item::User { content, .. } = &items[0] else {
            panic!()
        };
        assert!(matches!(&content[0], Part::Text { text } if text.contains("4 MB")));
        let Item::ToolResult { images, .. } = &items[1] else {
            panic!()
        };
        assert_eq!(images.len(), 1);
    }

    #[test]
    fn the_newest_message_keeps_its_pictures_whatever_their_size() {
        let mb = 1024 * 1024;
        let mut items = vec![shot(mb), user(vec![image(3 * mb), image(2 * mb)])];
        fit_images(&mut items, None);
        let Item::User { content, .. } = &items[1] else {
            panic!()
        };
        assert!(content.iter().all(|p| matches!(p, Part::Image { .. })));
        let Item::ToolResult { images, .. } = &items[0] else {
            panic!()
        };
        assert!(images.is_empty());
    }

    #[test]
    fn a_model_that_counts_pictures_gets_its_newest() {
        let mut items = vec![shot(10), shot(10), user(vec![image(10), image(10)])];
        fit_images(&mut items, Some(2));
        let Item::ToolResult { images, output, .. } = &items[1] else {
            panic!()
        };
        assert!(
            images.is_empty() && output.contains("at most 2 pictures"),
            "{output}"
        );
        let Item::User { content, .. } = &items[2] else {
            panic!()
        };
        assert!(content.iter().all(|p| matches!(p, Part::Image { .. })));
    }
}
