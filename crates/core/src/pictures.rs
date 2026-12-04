//! Pictures in a message from the client. A model set up without image input gets none: the message is refused
//! rather than sent, since a picture in the history would make every later request fail. A picture larger than
//! providers take, in pixels or in bytes, is sent as a smaller copy, so a screenshot from a large screen can be
//! pasted as it is.

use std::io::Cursor;

use base64::Engine;
use codezal_protocol::{ContentBlock, RpcError};
use codezal_providers::Part;
use image::{imageops::FilterType, DynamicImage, ImageFormat, ImageReader};

use crate::convert::blocks_to_parts;

/// The longest side a picture is sent with. Providers scale larger ones down themselves or refuse them.
pub const LONGEST: u32 = 2000;
/// The most bytes a picture is sent with: its base64 form stays under the 5 MB providers take per image.
pub const MOST_BYTES: usize = 3_750_000;
/// The formats every provider takes.
const TAKEN: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// A message's blocks as history parts, its pictures checked and made small enough to send.
pub fn prompt_parts(blocks: &[ContentBlock], image_input: bool) -> Result<Vec<Part>, RpcError> {
    let mut parts = blocks_to_parts(blocks);
    let pictures = parts
        .iter()
        .filter(|p| matches!(p, Part::Image { .. }))
        .count();
    if pictures > 0 && !image_input {
        return Err(RpcError::invalid_params(
            "this model is set up without image input (imageInput in the config); send the message without \
             the images",
        ));
    }
    let images = parts.iter_mut().filter_map(|p| match p {
        Part::Image { mime_type, data } => Some((mime_type, data)),
        _ => None,
    });
    for (n, (mime_type, data)) in images.enumerate() {
        {
            if let Some((mime, smaller)) = fit(mime_type, data).map_err(|e| {
                RpcError::invalid_params(format!("image {} cannot be sent: {e}", n + 1))
            })? {
                *mime_type = mime;
                *data = smaller;
            }
        }
    }
    Ok(parts)
}

/// A copy of a picture that providers take, or `None` when it can go as it is.
fn fit(mime: &str, data: &str) -> Result<Option<(String, String)>, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let bytes = b64
        .decode(data.trim())
        .map_err(|e| format!("it is not base64 ({e})"))?;
    let reader = || {
        ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())
    };
    let (w, h) = reader()?
        .into_dimensions()
        .map_err(|e| format!("it cannot be read ({e})"))?;
    // The type the bytes are, not the one the client named: a provider refuses a picture sent as another type.
    let actual = reader()?
        .format()
        .map(|f| f.to_mime_type())
        .unwrap_or_default();
    if w.max(h) <= LONGEST && bytes.len() <= MOST_BYTES && TAKEN.contains(&actual) {
        return Ok((actual != mime).then(|| (actual.to_string(), data.to_string())));
    }
    let mut picture = reader()?
        .decode()
        .map_err(|e| format!("it cannot be read ({e})"))?;
    if w.max(h) > LONGEST {
        picture = picture.resize(LONGEST, LONGEST, FilterType::Triangle);
    }
    let (mime, smaller) = encode(&picture)?;
    Ok(Some((mime.to_string(), b64.encode(smaller))))
}

/// The picture as PNG, which keeps a screenshot's text sharp, or as JPEG when the PNG is still too large.
fn encode(picture: &DynamicImage) -> Result<(&'static str, Vec<u8>), String> {
    let mut png = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    if png.len() <= MOST_BYTES {
        return Ok(("image/png", png));
    }
    for quality in [85, 60] {
        let mut jpeg = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality);
        picture
            .to_rgb8()
            .write_with_encoder(encoder)
            .map_err(|e| e.to_string())?;
        if jpeg.len() <= MOST_BYTES {
            return Ok(("image/jpeg", jpeg));
        }
    }
    Err(format!(
        "even a smaller copy is more than {} KB",
        MOST_BYTES / 1024
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> String {
        let picture = DynamicImage::new_rgb8(w, h);
        let mut out = Vec::new();
        picture
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(out)
    }

    fn details(e: &RpcError) -> String {
        e.data
            .as_ref()
            .map(|d| d["details"].to_string())
            .unwrap_or_default()
    }

    fn image(mime: &str, data: String) -> ContentBlock {
        ContentBlock::Image {
            data,
            mime_type: mime.to_string(),
            uri: None,
        }
    }

    fn size(part: &Part) -> (String, u32, u32) {
        let Part::Image { mime_type, data } = part else {
            panic!("not an image: {part:?}");
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        let (w, h) = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .unwrap()
            .into_dimensions()
            .unwrap();
        (mime_type.clone(), w, h)
    }

    #[test]
    fn a_small_picture_goes_as_it_is_and_a_large_one_is_scaled_down() {
        let small = png(40, 30);
        let parts = prompt_parts(
            &[
                ContentBlock::text("look"),
                image("image/png", small.clone()),
                image("image/png", png(4000, 1000)),
            ],
            true,
        )
        .unwrap();
        assert!(matches!(&parts[1], Part::Image { data, .. } if *data == small));
        assert_eq!(size(&parts[2]), ("image/png".into(), 2000, 500));
    }

    #[test]
    fn a_picture_is_sent_as_the_type_it_is() {
        let parts = prompt_parts(&[image("image/jpeg", png(10, 10))], true).unwrap();
        assert_eq!(size(&parts[0]), ("image/png".into(), 10, 10));
    }

    #[test]
    fn a_model_without_image_input_refuses_the_message() {
        let e = prompt_parts(&[image("image/png", png(10, 10))], false).unwrap_err();
        assert!(details(&e).contains("imageInput"), "{e:?}");
        // Text alone still goes.
        assert!(prompt_parts(&[ContentBlock::text("hi")], false).is_ok());
    }

    #[test]
    fn what_is_not_a_picture_is_refused() {
        let e = prompt_parts(&[image("image/png", "bm90IGFuIGltYWdl".into())], true).unwrap_err();
        assert!(details(&e).contains("image 1 cannot be sent"), "{e:?}");
    }
}
