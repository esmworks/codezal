//! The row above the composer's words: its pictures as thumbnails, then its files and folders as cards with their
//! names. A press on a picture opens it large over the window; ← and → go through all the composer's pictures there,
//! Escape or the close button shuts it.
//!
//! The composer's own row opens each picture alone, so the window draws the pictures here and tells the composer it
//! has none of its own to draw (see `composer_attachments`).

use std::path::PathBuf;
use std::sync::Arc;

use rune::{El, SurfaceFit, el, icon};
use session_view::TimelineHost;
use session_view::composer::attachments as kit;
use session_view::images::{Strip, opens};
use session_view::palette::Pal;

use crate::host::Host;

/// The gallery the composer's pictures make: one, so the viewer steps from one to the next.
const GALLERY: &str = "composer";

/// A thumbnail's size, as the composer's own row draws one.
const THUMB: (f32, f32) = (78.0, 52.0);

/// A card's width, as the composer's own row draws one.
const CARD: f32 = 160.0;

/// The composer's pictures, files and folders, as chips for its row.
pub fn row(s: &Host, p: &Pal) -> Vec<El> {
    let mut out = Vec::new();
    let files: Arc<[_]> = s.attach.files.clone().into();
    for (i, f) in files.iter().enumerate() {
        let image = s
            .media_store()
            .image_sized(f, CARD)
            .filter(|img| img.error().is_none());
        let (w, body) = match image {
            Some(img) => {
                let thumb = el()
                    .key("composer-thumb")
                    .size(THUMB.0, THUMB.1)
                    .radius(6.0)
                    .fill(p.layer2)
                    .pixels_fit(img.pixels(), SurfaceFit::Fill)
                    .cursor(rune::Cursor::ZoomIn)
                    .child(
                        el().key("composer-thumb-ring")
                            .absolute(0.0, 0.0)
                            .size(THUMB.0, THUMB.1)
                            .radius(6.0)
                            .box_shadow(Pal::ring_in(p.border)),
                    );
                let held = el().size(THUMB.0, THUMB.1);
                let strip = Strip::new(GALLERY, files.clone(), i);
                (THUMB.0, opens(s, thumb, held, strip, img, None))
            }
            None => (
                CARD,
                kit::card(p, &f.name, kit::type_label(&f.name))
                    .help(f.name.clone())
                    .help_above(),
            ),
        };
        let remove = kit::remove_button(p, &f.name, w, move |s: &mut Host| {
            crate::attach::remove(s, i)
        });
        out.push(chip(format!("composer-picture-{i}"), body, remove));
    }
    for l in &s.attach.paths {
        let name = l.name();
        let (glyph, kind) = if l.folder {
            (&crate::icons::FOLDER, words::folder().to_owned())
        } else {
            (&crate::icons::FILE, kit::type_label(&name))
        };
        let card = kit::context_card(p, &name, icon(glyph, 12.0).color(p.muted), kind)
            .help(l.path.display().to_string())
            .help_above();
        let gone: PathBuf = l.path.clone();
        let remove = kit::remove_button(p, &name, CARD, move |s: &mut Host| {
            crate::attach::unlink(s, &gone)
        });
        out.push(chip(
            format!("composer-path-{}", l.path.display()),
            card,
            remove,
        ));
    }
    out
}

/// A chip whose remove button shows while the pointer or focus is on it.
fn chip(key: String, body: El, remove: El) -> El {
    el().key(key)
        .self_start()
        .hover_group_focus()
        .hover_motion(session_view::style::INSTANT, session_view::style::INSTANT)
        .child(body)
        .child(remove)
}

mod words {
    use crate::words::pick;

    pub fn folder() -> &'static str {
        pick("Klasör", "Folder")
    }
}
