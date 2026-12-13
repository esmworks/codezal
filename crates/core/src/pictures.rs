//! Pictures and PDFs in a message from the client. A model set up without image input gets no picture, and one
//! that takes no PDFs gets no PDF: the message is refused rather than sent, since either in the history would make
//! every later request fail. A picture larger than providers take, in pixels or in bytes, is sent as a smaller
//! copy, so a screenshot from a large screen can be pasted as it is; a PDF larger than read sends is refused.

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

/// What the model of a message takes besides text.
#[derive(Debug, Clone, Copy)]
pub struct Takes {
    pub images: bool,
    pub pdfs: bool,
}

impl Takes {
    /// What the model `session_model` resolves to takes. A model that cannot be resolved is taken to read PDFs
    /// only if the config says so; its request fails on its own anyway.
    pub fn of(eng: &crate::Engine, session_model: Option<&str>) -> Takes {
        let provider_id = eng.provider_id(session_model);
        Takes {
            images: eng.config.image_input,
            pdfs: match eng.resolve(session_model) {
                Ok((provider, model)) => {
                    pdf_input(eng, provider_id.as_deref(), &model, provider.as_ref())
                }
                Err(_) => eng.config.pdf_input == Some(true),
            },
        }
    }
}

/// Whether `model` at provider `provider_id` is sent PDFs: as the config's `pdfInput` says; unset, as the model
/// lists say it reads; for a model no list has, where the endpoint is known to take them (the API's own).
pub fn pdf_input(
    eng: &crate::Engine,
    provider_id: Option<&str>,
    model: &str,
    provider: &dyn codezal_providers::Provider,
) -> bool {
    eng.config
        .pdf_input
        .or_else(|| eng.prices.reads_pdf(provider_id, model))
        .unwrap_or_else(|| provider.takes_pdf())
}

/// Most pictures `model` at provider `provider_id` takes in one request, where a limit is known: DeepSeek's
/// models take four, through a gateway too, so the model's name is looked at as well as the provider's.
pub fn max_images(provider_id: Option<&str>, model: &str) -> Option<usize> {
    let deepseek = |s: &str| s.to_ascii_lowercase().contains("deepseek");
    (provider_id.is_some_and(deepseek) || deepseek(model)).then_some(4)
}

/// A message's blocks as history parts, its pictures checked and made small enough to send, its PDFs checked.
pub fn prompt_parts(blocks: &[ContentBlock], takes: Takes) -> Result<Vec<Part>, RpcError> {
    let image_input = takes.images;
    let mut parts = blocks_to_parts(blocks);
    check_pdfs(&mut parts, takes.pdfs)?;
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

/// Refuses a message whose PDFs the model takes none of, or one that is not a PDF or larger than can be sent, and
/// counts the pages of the rest.
fn check_pdfs(parts: &mut [Part], pdf_input: bool) -> Result<(), RpcError> {
    use codezal_providers::documents::{pdf_pages, MAX_PDF_BYTES, MAX_PDF_PAGES};
    let b64 = base64::engine::general_purpose::STANDARD;
    let documents = parts.iter_mut().filter_map(|p| match p {
        Part::Document {
            data, name, pages, ..
        } => Some((name, data, pages)),
        _ => None,
    });
    for (name, data, pages) in documents {
        if !pdf_input {
            return Err(RpcError::invalid_params(
                "this model is not set up to read PDFs (pdfInput in the config); send the message without the \
                 PDF, or its path for the model to read another way",
            ));
        }
        let cannot =
            |why: String| RpcError::invalid_params(format!("{name} cannot be sent: {why}"));
        let bytes = b64
            .decode(data.trim())
            .map_err(|e| cannot(format!("it is not base64 ({e})")))?;
        if !bytes.starts_with(b"%PDF-") {
            return Err(cannot("it is not a PDF".into()));
        }
        if bytes.len() as u64 > MAX_PDF_BYTES {
            return Err(cannot(format!(
                "it is {} KB, more than the {} KB a PDF may be",
                bytes.len() / 1024,
                MAX_PDF_BYTES / 1024
            )));
        }
        let n = pdf_pages(&bytes);
        if n > MAX_PDF_PAGES {
            return Err(cannot(format!(
                "it has {n} pages, more than the {MAX_PDF_PAGES} a request may carry"
            )));
        }
        *pages = n;
    }
    Ok(())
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

    #[test]
    fn deepseek_models_take_four_pictures_through_a_gateway_too() {
        assert_eq!(max_images(Some("deepseek"), "deepseek-chat"), Some(4));
        assert_eq!(
            max_images(Some("openrouter"), "deepseek/deepseek-v4"),
            Some(4)
        );
        assert_eq!(max_images(Some("anthropic"), "claude-sonnet-5-5"), None);
    }

    const BOTH: Takes = Takes {
        images: true,
        pdfs: true,
    };
    const NONE: Takes = Takes {
        images: false,
        pdfs: false,
    };

    fn pdf(bytes: &[u8]) -> ContentBlock {
        ContentBlock::Resource {
            resource: codezal_protocol::acp::EmbeddedResource {
                uri: "file:///tmp/spec.pdf".into(),
                text: None,
                blob: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
                mime_type: Some("application/pdf".into()),
            },
        }
    }

    #[test]
    fn an_attached_pdf_goes_as_a_document_where_the_model_reads_pdfs() {
        let parts = prompt_parts(&[pdf(b"%PDF-1.7\n")], BOTH).unwrap();
        assert!(
            matches!(&parts[0], Part::Document { name, pages, .. } if name == "spec.pdf" && *pages == 1)
        );
        let e = prompt_parts(&[pdf(b"%PDF-1.7\n")], NONE).unwrap_err();
        assert!(details(&e).contains("pdfInput"), "{e:?}");
        let e = prompt_parts(&[pdf(b"not a pdf")], BOTH).unwrap_err();
        assert!(details(&e).contains("not a PDF"), "{e:?}");
    }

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
            BOTH,
        )
        .unwrap();
        assert!(matches!(&parts[1], Part::Image { data, .. } if *data == small));
        assert_eq!(size(&parts[2]), ("image/png".into(), 2000, 500));
    }

    #[test]
    fn a_picture_is_sent_as_the_type_it_is() {
        let parts = prompt_parts(&[image("image/jpeg", png(10, 10))], BOTH).unwrap();
        assert_eq!(size(&parts[0]), ("image/png".into(), 10, 10));
    }

    #[test]
    fn a_model_without_image_input_refuses_the_message() {
        let e = prompt_parts(&[image("image/png", png(10, 10))], NONE).unwrap_err();
        assert!(details(&e).contains("imageInput"), "{e:?}");
        // Text alone still goes.
        assert!(prompt_parts(&[ContentBlock::text("hi")], NONE).is_ok());
    }

    #[test]
    fn what_is_not_a_picture_is_refused() {
        let e = prompt_parts(&[image("image/png", "bm90IGFuIGltYWdl".into())], BOTH).unwrap_err();
        assert!(details(&e).contains("image 1 cannot be sent"), "{e:?}");
    }
}
