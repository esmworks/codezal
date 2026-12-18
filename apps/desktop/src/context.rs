//! How full the chat's context window is: a ring and its percentage in the composer's toolbar, filled as far
//! as the last `usage_update` said, amber past 80 % and red past 95 %, with the token counts on hover.
//!
//! Rune draws icons from static SVG, so the ring is a track under one of twelve arcs, the nearest step to the
//! share used.

use rune::{El, Icon, el, icon, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::settings::view::style;
use crate::words;

macro_rules! ring {
    ($name:ident, $id:literal, $body:literal) => {
        static $name: Icon = Icon {
            name: $id,
            view: 24.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round">"#,
                $body,
                "</g>"
            ),
        };
    };
}

ring!(TRACK, "context-track", r#"<circle cx="12" cy="12" r="9"/>"#);
ring!(S1, "context-1", r#"<path d="M12 3A9 9 0 0 1 16.50 4.21"/>"#);
ring!(S2, "context-2", r#"<path d="M12 3A9 9 0 0 1 19.79 7.50"/>"#);
ring!(
    S3,
    "context-3",
    r#"<path d="M12 3A9 9 0 0 1 21.00 12.00"/>"#
);
ring!(
    S4,
    "context-4",
    r#"<path d="M12 3A9 9 0 0 1 19.79 16.50"/>"#
);
ring!(
    S5,
    "context-5",
    r#"<path d="M12 3A9 9 0 0 1 16.50 19.79"/>"#
);
ring!(
    S6,
    "context-6",
    r#"<path d="M12 3A9 9 0 0 1 12.00 21.00"/>"#
);
ring!(S7, "context-7", r#"<path d="M12 3A9 9 0 1 1 7.50 19.79"/>"#);
ring!(S8, "context-8", r#"<path d="M12 3A9 9 0 1 1 4.21 16.50"/>"#);
ring!(S9, "context-9", r#"<path d="M12 3A9 9 0 1 1 3.00 12.00"/>"#);
ring!(
    S10,
    "context-10",
    r#"<path d="M12 3A9 9 0 1 1 4.21 7.50"/>"#
);
ring!(
    S11,
    "context-11",
    r#"<path d="M12 3A9 9 0 1 1 7.50 4.21"/>"#
);

static STEPS: [&Icon; 12] = [
    &S1, &S2, &S3, &S4, &S5, &S6, &S7, &S8, &S9, &S10, &S11, &TRACK,
];

/// The share of the window used, 0 to 100; none when the agent has not said how big the window is.
pub fn percent(used: u64, size: u64) -> Option<f64> {
    (size > 0).then(|| (used as f64 / size as f64 * 100.0).clamp(0.0, 100.0))
}

/// The arc for `percent`: none below half a step, the full circle at the top.
fn step(percent: f64) -> Option<&'static Icon> {
    let n = (percent / 100.0 * 12.0).round() as usize;
    n.checked_sub(1).and_then(|i| STEPS.get(i.min(11))).copied()
}

/// Token counts as people read them: 950, 12.4k, 1.2M.
pub fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => trim(format!("{:.1}", n as f64 / 1_000.0)) + "k",
        _ => trim(format!("{:.1}", n as f64 / 1_000_000.0)) + "M",
    }
}

fn trim(s: String) -> String {
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
}

/// The ring and percentage for the open chat, once its agent has said how full it is.
pub fn ring(s: &Host, p: &Pal) -> Option<El> {
    let (used, size) = s.fold.context?;
    let share = percent(used, size)?;
    let rounded = share.round();
    let tint = if share >= 95.0 {
        p.danger
    } else if share >= 80.0 {
        crate::choices::caution(p)
    } else {
        p.muted
    };
    let size_pt = 16.0;
    let arc = step(share).map(|i| icon(i, size_pt).color(tint).absolute(0.0, 0.0));
    let dial = el()
        .w(size_pt)
        .h(size_pt)
        .child(icon(&TRACK, size_pt).color(p.hover).absolute(0.0, 0.0))
        .children(arc);
    Some(
        rune::row()
            .key("composer-context")
            .h(28.0)
            .px(4.0)
            .gap(6.0)
            .center_y()
            .help(words::context_used(
                &tokens(used),
                &tokens(size),
                rounded as u64,
            ))
            .child(dial)
            .child(
                text(words::context_percent(rounded.clamp(0.0, 100.0) as u32))
                    .font(style(13.0, 400.0))
                    .color(tint),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_needs_a_window_size_and_stays_within_bounds() {
        assert_eq!(percent(10, 0), None);
        assert_eq!(percent(50, 200), Some(25.0));
        assert_eq!(percent(300, 200), Some(100.0));
    }

    #[test]
    fn the_ring_fills_by_twelfths_and_shows_nothing_for_an_empty_window() {
        assert!(step(2.0).is_none());
        assert_eq!(step(25.0).map(|i| i.name), Some("context-3"));
        assert_eq!(step(100.0).map(|i| i.name), Some("context-track"));
    }

    #[test]
    fn token_counts_read_short() {
        assert_eq!(tokens(950), "950");
        assert_eq!(tokens(12_400), "12.4k");
        assert_eq!(tokens(200_000), "200k");
        assert_eq!(tokens(1_000_000), "1M");
    }
}
