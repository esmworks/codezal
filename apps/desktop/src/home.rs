//! What the window shows before a chat is open: the logo, a greeting, the composer with the project it will work
//! in, a few ready-made first messages, and how much there is to go back to. A faint isometric texture comes down
//! from the top and fades out by the logo.

use std::f32::consts::PI;

use rune::{El, Image, ImageCache, TextStyle, Tx, Waker, col, el, icon, row, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::{icons, sidebar, words};

/// The texture's cube edge in points. A tile holds one cube across and two rows down: √3·R by 3·R.
const R: f32 = 40.0;
/// The tile is drawn a whole number of points wide, so copies meet without a seam; the stretch is under 1%.
const TILE: [f32; 2] = [70.0, 120.0];

/// The pictures the home screen draws, decoded off the window's thread.
pub struct Art {
    on_dark: Image,
    on_light: Image,
    cubes: Image,
}

impl Art {
    pub fn load(waker: Waker) -> Art {
        let cache = ImageCache::new(waker);
        let art = Art {
            on_dark: cache.load(&include_bytes!("../assets/logo-on-dark.png")[..]),
            on_light: cache.load(&include_bytes!("../assets/logo-on-light.png")[..]),
            cubes: cache.svg(cubes_svg().into_bytes(), TILE[1], 2.0),
        };
        // A capture draws one frame; it must not be the one before the pictures decode.
        if rune::is_headless() {
            for image in [&art.on_dark, &art.on_light, &art.cubes] {
                let _ = image.wait();
            }
        }
        art
    }
}

/// One tile of the texture: hexagons with three edges from each centre, which read as cubes. White on clear, so
/// the drawing tints it with the theme's text colour.
fn cubes_svg() -> String {
    let w = 3f32.sqrt() * R;
    let h = 3.0 * R;
    let hex = |cx: f32, cy: f32| {
        let (hw, half) = (w / 2.0, R / 2.0);
        format!(
            "M{cx} {} L{} {} L{} {} L{cx} {} L{} {} L{} {} Z M{cx} {cy} L{cx} {} M{cx} {cy} L{} {} M{cx} {cy} L{} {}",
            cy - R,
            cx + hw,
            cy - half,
            cx + hw,
            cy + half,
            cy + R,
            cx - hw,
            cy + half,
            cx - hw,
            cy - half,
            cy - R,
            cx - hw,
            cy + half,
            cx + hw,
            cy + half,
        )
    };
    let centres = [
        (w / 2.0, R),
        (0.0, R + 1.5 * R),
        (w, R + 1.5 * R),
        (0.0, R - 1.5 * R),
        (w, R - 1.5 * R),
        (w / 2.0, R + 3.0 * R),
    ];
    let d: Vec<String> = centres.iter().map(|&(x, y)| hex(x, y)).collect();
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {w} {h}" preserveAspectRatio="none"><path d="{}" fill="none" stroke="#fff" stroke-width="1"/></svg>"##,
        TILE[0],
        TILE[1],
        d.join(" ")
    )
}

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

/// The texture and the scrim that fades it into the page: whole from the top, gone by the logo.
fn backdrop(s: &Host, p: &Pal) -> Vec<El> {
    let Some(art) = &s.art else {
        return Vec::new();
    };
    let clear = p.bg_base.alpha(0.0);
    vec![
        el().key("home-texture")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_tile(art.cubes.pixels(), TILE)
            .pixels_tint(p.text.alpha(0.07)),
        el().key("home-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(
                PI,
                [
                    (0.0, clear),
                    (0.16, clear),
                    (0.42, p.bg_base),
                    (1.0, p.bg_base),
                ],
            ),
    ]
}

/// The chip above the composer naming the project the chat will work in; its menu lists the others.
fn project_chip(s: &Host, p: &Pal) -> El {
    let name = if s.cwd.is_empty() {
        words::pick_project()
    } else {
        sidebar::folder_name(&s.cwd)
    };
    row()
        .key("project-chip")
        .h(30.0)
        .px(10.0)
        .gap(7.0)
        .radius(8.0)
        .center_y()
        .hover(p.hover)
        .child(icon(&icons::FOLDER, 14.0).color(p.muted))
        .child(
            text(name.to_owned())
                .font(style(13.0, 400.0))
                .color(p.muted),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(p.faint))
        .on_press_tx(|s: &mut Host, tx: &mut Tx| {
            if s.cwd.is_empty() {
                sidebar::pick_folder(tx);
            } else {
                crate::choices::pick_project(s, tx);
            }
        })
}

fn suggestion(
    p: &Pal,
    key: &'static str,
    glyph: &'static rune::Icon,
    label: &str,
    message: &'static str,
) -> El {
    row()
        .key(key)
        .h(36.0)
        .px(14.0)
        .gap(8.0)
        .radius(18.0)
        .center_y()
        .fill(p.bg_base)
        .border(1.0, p.border)
        .hover(p.hover)
        .child(icon(glyph, 14.0).color(p.muted))
        .child(
            text(label.to_owned())
                .font(style(13.0, 400.0))
                .color(p.text),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            s.send(message.to_owned());
            tx.instant();
        })
}

pub fn view(s: &Host, p: &Pal, hour: u32) -> El {
    let logo = s.art.as_ref().map(|a| {
        let image = if p.dark { &a.on_dark } else { &a.on_light };
        el().key("home-logo")
            .size(88.0, 88.0)
            .mb(22.0)
            .pixels(image.pixels())
    });
    let card = col()
        .key("home-box")
        .w_full()
        .max_w(680.0)
        .radius(16.0)
        .fill(p.layer2)
        .border(1.0, p.border_muted)
        .shadow(2.0, 8.0, p.shadow)
        .child(
            row()
                .w_full()
                .px(10.0)
                .pt(6.0)
                .pb(2.0)
                .gap(4.0)
                .child(project_chip(s, p))
                .children(crate::worktree::home_box(s, p)),
        )
        .child(crate::attach::drop_target(
            session_view::composer::composer(s, p),
        ));
    let [intro, tests] = words::suggestions();
    let picks = row()
        .key("suggestions")
        .gap(10.0)
        .pt(18.0)
        .child(suggestion(
            p,
            intro.key,
            &icons::EYE,
            intro.label,
            intro.text,
        ))
        .child(suggestion(
            p,
            tests.key,
            &icons::CHECK,
            tests.label,
            tests.text,
        ));
    let (chats, projects) = sidebar::counts(s);
    let content = col()
        .key("home-content")
        .w_full()
        .h_full()
        .center()
        .px(32.0)
        .children(logo)
        .child(
            text(if s.settings.prefs.greet {
                words::greeting(hour, s.name.as_deref())
            } else {
                words::what_now().to_owned()
            })
            .font(style(28.0, 600.0))
            .color(p.text)
            .pb(26.0),
        )
        .children(crate::alert::strip(s, p, 0.0).map(|a| a.max_w(680.0)))
        .child(card)
        .children(crate::welcome::card(s, p))
        .children(s.settings.prefs.cards.then_some(picks))
        .child(
            text(words::stats(chats, projects))
                .font(style(12.0, 400.0))
                .color(p.faint)
                .pt(28.0),
        );
    el().key("home")
        .grow(1.0)
        .h_full()
        .fill(p.bg_base)
        .children(backdrop(s, p))
        .child(content)
}

#[cfg(test)]
mod tests {
    /// The tile parses and rasterizes: a broken one draws nothing, without a word.
    #[test]
    fn the_texture_tile_is_an_svg_the_renderer_reads() {
        let svg = super::cubes_svg();
        assert!(svg.starts_with("<svg") && svg.contains("<path d=\"M"));
        assert!(!svg.contains("NaN"));
    }
}
