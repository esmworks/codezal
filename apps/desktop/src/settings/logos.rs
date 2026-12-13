//! The logos of the services in the catalog, each a 96-pixel PNG kept in the app. They are decoded off the window's
//! thread the first time the Services page opens; a service with no logo here, or one whose logo has not decoded
//! yet, shows its first letter on a plain tile.
//!
//! The logos are trademarks of their owners, shown only to tell the services apart.

use std::collections::HashMap;

use rune::{Color, El, Image, ImageCache, Waker, el, text};
use session_view::palette::Pal;

use super::view::style;

pub struct Logos(HashMap<&'static str, Image>);

impl Logos {
    pub fn load(waker: Waker) -> Logos {
        let cache = ImageCache::new(waker);
        let logos = Logos(
            FILES
                .iter()
                .map(|(id, bytes)| (*id, cache.load(*bytes)))
                .collect(),
        );
        // A capture draws one frame; it must not be the one before the logos decode.
        if rune::is_headless() {
            for image in logos.0.values() {
                let _ = image.wait();
            }
        }
        logos
    }
}

/// The logo of the catalog service `id` at `size` points, or the first letter of `name`.
pub fn logo(p: &Pal, logos: Option<&Logos>, id: Option<&str>, name: &str, size: f32) -> El {
    let radius = (size * 0.25).round();
    let image = logos
        .zip(id)
        .and_then(|(l, id)| l.0.get(id))
        .filter(|i| i.is_ready() && i.error().is_none());
    match image {
        Some(image) => el()
            .w(size)
            .h(size)
            .radius(radius)
            .fill(Color::WHITE)
            .border(1.0, p.border_muted)
            .clip_rounded(radius)
            .child(el().w_full().h_full().pixels(image.pixels())),
        None => {
            let letter = name
                .trim()
                .chars()
                .next()
                .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect());
            el().w(size)
                .h(size)
                .radius(radius)
                .fill(p.layer2)
                .border(1.0, p.border_muted)
                .center()
                .child(text(letter).font(style(size * 0.42, 600.0)).color(p.muted))
        }
    }
}

const FILES: &[(&str, &[u8])] = &[
    (
        "atlassian",
        include_bytes!("../../assets/services/atlassian.png"),
    ),
    (
        "basecamp",
        include_bytes!("../../assets/services/basecamp.png"),
    ),
    (
        "clickup",
        include_bytes!("../../assets/services/clickup.png"),
    ),
    ("linear", include_bytes!("../../assets/services/linear.png")),
    (
        "monday-com",
        include_bytes!("../../assets/services/monday-com.png"),
    ),
    (
        "productboard",
        include_bytes!("../../assets/services/productboard.png"),
    ),
    (
        "shortcut",
        include_bytes!("../../assets/services/shortcut.png"),
    ),
    (
        "todoist",
        include_bytes!("../../assets/services/todoist.png"),
    ),
    (
        "airtable",
        include_bytes!("../../assets/services/airtable.png"),
    ),
    (
        "aws-knowledge",
        include_bytes!("../../assets/services/aws-knowledge.png"),
    ),
    ("coda", include_bytes!("../../assets/services/coda.png")),
    (
        "context7",
        include_bytes!("../../assets/services/context7.png"),
    ),
    (
        "deepwiki",
        include_bytes!("../../assets/services/deepwiki.png"),
    ),
    (
        "dropbox",
        include_bytes!("../../assets/services/dropbox.png"),
    ),
    ("egnyte", include_bytes!("../../assets/services/egnyte.png")),
    (
        "evernote",
        include_bytes!("../../assets/services/evernote.png"),
    ),
    (
        "gitbook",
        include_bytes!("../../assets/services/gitbook.png"),
    ),
    ("guru", include_bytes!("../../assets/services/guru.png")),
    (
        "microsoft-learn",
        include_bytes!("../../assets/services/microsoft-learn.png"),
    ),
    (
        "mintlify",
        include_bytes!("../../assets/services/mintlify.png"),
    ),
    ("notion", include_bytes!("../../assets/services/notion.png")),
    (
        "raindrop-io",
        include_bytes!("../../assets/services/raindrop-io.png"),
    ),
    (
        "readwise",
        include_bytes!("../../assets/services/readwise.png"),
    ),
    (
        "cal-com",
        include_bytes!("../../assets/services/cal-com.png"),
    ),
    (
        "calendly",
        include_bytes!("../../assets/services/calendly.png"),
    ),
    (
        "dialpad",
        include_bytes!("../../assets/services/dialpad.png"),
    ),
    ("fathom", include_bytes!("../../assets/services/fathom.png")),
    (
        "fireflies",
        include_bytes!("../../assets/services/fireflies.png"),
    ),
    (
        "granola",
        include_bytes!("../../assets/services/granola.png"),
    ),
    ("krisp", include_bytes!("../../assets/services/krisp.png")),
    (
        "otter-ai",
        include_bytes!("../../assets/services/otter-ai.png"),
    ),
    ("tl-dv", include_bytes!("../../assets/services/tl-dv.png")),
    ("canva", include_bytes!("../../assets/services/canva.png")),
    (
        "contentful",
        include_bytes!("../../assets/services/contentful.png"),
    ),
    (
        "excalidraw",
        include_bytes!("../../assets/services/excalidraw.png"),
    ),
    ("framer", include_bytes!("../../assets/services/framer.png")),
    ("gamma", include_bytes!("../../assets/services/gamma.png")),
    ("lucid", include_bytes!("../../assets/services/lucid.png")),
    ("miro", include_bytes!("../../assets/services/miro.png")),
    ("mural", include_bytes!("../../assets/services/mural.png")),
    ("sanity", include_bytes!("../../assets/services/sanity.png")),
    (
        "webflow",
        include_bytes!("../../assets/services/webflow.png"),
    ),
    (
        "whimsical",
        include_bytes!("../../assets/services/whimsical.png"),
    ),
    ("wix", include_bytes!("../../assets/services/wix.png")),
    (
        "wordpress-com",
        include_bytes!("../../assets/services/wordpress-com.png"),
    ),
    (
        "algolia",
        include_bytes!("../../assets/services/algolia.png"),
    ),
    (
        "buildkite",
        include_bytes!("../../assets/services/buildkite.png"),
    ),
    (
        "circleci",
        include_bytes!("../../assets/services/circleci.png"),
    ),
    ("clerk", include_bytes!("../../assets/services/clerk.png")),
    (
        "clickhouse",
        include_bytes!("../../assets/services/clickhouse.png"),
    ),
    (
        "cloudflare",
        include_bytes!("../../assets/services/cloudflare.png"),
    ),
    (
        "cloudflare-docs",
        include_bytes!("../../assets/services/cloudflare-docs.png"),
    ),
    (
        "devcycle",
        include_bytes!("../../assets/services/devcycle.png"),
    ),
    (
        "digitalocean",
        include_bytes!("../../assets/services/digitalocean.png"),
    ),
    ("github", include_bytes!("../../assets/services/github.png")),
    ("gitlab", include_bytes!("../../assets/services/gitlab.png")),
    ("heroku", include_bytes!("../../assets/services/heroku.png")),
    (
        "instantdb",
        include_bytes!("../../assets/services/instantdb.png"),
    ),
    ("jam", include_bytes!("../../assets/services/jam.png")),
    ("neon", include_bytes!("../../assets/services/neon.png")),
    (
        "netlify",
        include_bytes!("../../assets/services/netlify.png"),
    ),
    (
        "postman",
        include_bytes!("../../assets/services/postman.png"),
    ),
    (
        "prisma-postgres",
        include_bytes!("../../assets/services/prisma-postgres.png"),
    ),
    (
        "railway",
        include_bytes!("../../assets/services/railway.png"),
    ),
    ("render", include_bytes!("../../assets/services/render.png")),
    ("retool", include_bytes!("../../assets/services/retool.png")),
    (
        "semgrep",
        include_bytes!("../../assets/services/semgrep.png"),
    ),
    (
        "statsig",
        include_bytes!("../../assets/services/statsig.png"),
    ),
    (
        "supabase",
        include_bytes!("../../assets/services/supabase.png"),
    ),
    (
        "upstash",
        include_bytes!("../../assets/services/upstash.png"),
    ),
    ("vercel", include_bytes!("../../assets/services/vercel.png")),
    ("workos", include_bytes!("../../assets/services/workos.png")),
    ("axiom", include_bytes!("../../assets/services/axiom.png")),
    (
        "cloudflare-observability",
        include_bytes!("../../assets/services/cloudflare-observability.png"),
    ),
    (
        "cloudflare-radar",
        include_bytes!("../../assets/services/cloudflare-radar.png"),
    ),
    (
        "datadog",
        include_bytes!("../../assets/services/datadog.png"),
    ),
    (
        "grafana",
        include_bytes!("../../assets/services/grafana.png"),
    ),
    (
        "honeycomb",
        include_bytes!("../../assets/services/honeycomb.png"),
    ),
    (
        "incident-io",
        include_bytes!("../../assets/services/incident-io.png"),
    ),
    (
        "new-relic",
        include_bytes!("../../assets/services/new-relic.png"),
    ),
    ("rootly", include_bytes!("../../assets/services/rootly.png")),
    ("sentry", include_bytes!("../../assets/services/sentry.png")),
    ("vanta", include_bytes!("../../assets/services/vanta.png")),
    (
        "amplitude",
        include_bytes!("../../assets/services/amplitude.png"),
    ),
    ("hex", include_bytes!("../../assets/services/hex.png")),
    (
        "mixpanel",
        include_bytes!("../../assets/services/mixpanel.png"),
    ),
    ("pendo", include_bytes!("../../assets/services/pendo.png")),
    (
        "posthog",
        include_bytes!("../../assets/services/posthog.png"),
    ),
    (
        "thoughtspot",
        include_bytes!("../../assets/services/thoughtspot.png"),
    ),
    (
        "apollo-io",
        include_bytes!("../../assets/services/apollo-io.png"),
    ),
    ("attio", include_bytes!("../../assets/services/attio.png")),
    ("close", include_bytes!("../../assets/services/close.png")),
    ("gong", include_bytes!("../../assets/services/gong.png")),
    ("hunter", include_bytes!("../../assets/services/hunter.png")),
    (
        "instantly",
        include_bytes!("../../assets/services/instantly.png"),
    ),
    (
        "pandadoc",
        include_bytes!("../../assets/services/pandadoc.png"),
    ),
    (
        "zoominfo",
        include_bytes!("../../assets/services/zoominfo.png"),
    ),
    (
        "help-scout",
        include_bytes!("../../assets/services/help-scout.png"),
    ),
    (
        "intercom",
        include_bytes!("../../assets/services/intercom.png"),
    ),
    (
        "beehiiv",
        include_bytes!("../../assets/services/beehiiv.png"),
    ),
    ("buffer", include_bytes!("../../assets/services/buffer.png")),
    (
        "customer-io",
        include_bytes!("../../assets/services/customer-io.png"),
    ),
    (
        "jotform",
        include_bytes!("../../assets/services/jotform.png"),
    ),
    (
        "klaviyo",
        include_bytes!("../../assets/services/klaviyo.png"),
    ),
    ("resend", include_bytes!("../../assets/services/resend.png")),
    (
        "semrush",
        include_bytes!("../../assets/services/semrush.png"),
    ),
    ("tally", include_bytes!("../../assets/services/tally.png")),
    (
        "typeform",
        include_bytes!("../../assets/services/typeform.png"),
    ),
    (
        "airwallex",
        include_bytes!("../../assets/services/airwallex.png"),
    ),
    (
        "daloopa",
        include_bytes!("../../assets/services/daloopa.png"),
    ),
    (
        "factset",
        include_bytes!("../../assets/services/factset.png"),
    ),
    (
        "mercury",
        include_bytes!("../../assets/services/mercury.png"),
    ),
    (
        "morningstar",
        include_bytes!("../../assets/services/morningstar.png"),
    ),
    ("paddle", include_bytes!("../../assets/services/paddle.png")),
    ("paypal", include_bytes!("../../assets/services/paypal.png")),
    (
        "pitchbook",
        include_bytes!("../../assets/services/pitchbook.png"),
    ),
    ("plaid", include_bytes!("../../assets/services/plaid.png")),
    ("ramp", include_bytes!("../../assets/services/ramp.png")),
    ("square", include_bytes!("../../assets/services/square.png")),
    ("stripe", include_bytes!("../../assets/services/stripe.png")),
    ("15five", include_bytes!("../../assets/services/15five.png")),
    (
        "greenhouse",
        include_bytes!("../../assets/services/greenhouse.png"),
    ),
    ("remote", include_bytes!("../../assets/services/remote.png")),
    (
        "workable",
        include_bytes!("../../assets/services/workable.png"),
    ),
    ("ifttt", include_bytes!("../../assets/services/ifttt.png")),
    ("make", include_bytes!("../../assets/services/make.png")),
    ("zapier", include_bytes!("../../assets/services/zapier.png")),
    ("apify", include_bytes!("../../assets/services/apify.png")),
    (
        "bright-data",
        include_bytes!("../../assets/services/bright-data.png"),
    ),
    ("exa", include_bytes!("../../assets/services/exa.png")),
    (
        "kiwi-com",
        include_bytes!("../../assets/services/kiwi-com.png"),
    ),
    ("mapbox", include_bytes!("../../assets/services/mapbox.png")),
    ("tavily", include_bytes!("../../assets/services/tavily.png")),
    (
        "elevenlabs",
        include_bytes!("../../assets/services/elevenlabs.png"),
    ),
    (
        "hugging-face",
        include_bytes!("../../assets/services/hugging-face.png"),
    ),
    (
        "invideo",
        include_bytes!("../../assets/services/invideo.png"),
    ),
    ("mux", include_bytes!("../../assets/services/mux.png")),
    (
        "replicate",
        include_bytes!("../../assets/services/replicate.png"),
    ),
    ("vimeo", include_bytes!("../../assets/services/vimeo.png")),
    ("asana", include_bytes!("../../assets/services/asana.png")),
    ("box", include_bytes!("../../assets/services/box.png")),
    (
        "google-docs",
        include_bytes!("../../assets/services/google-docs.png"),
    ),
    (
        "google-drive",
        include_bytes!("../../assets/services/google-drive.png"),
    ),
    (
        "google-sheets",
        include_bytes!("../../assets/services/google-sheets.png"),
    ),
    (
        "google-slides",
        include_bytes!("../../assets/services/google-slides.png"),
    ),
    (
        "discord",
        include_bytes!("../../assets/services/discord.png"),
    ),
    ("gmail", include_bytes!("../../assets/services/gmail.png")),
    (
        "google-chat",
        include_bytes!("../../assets/services/google-chat.png"),
    ),
    (
        "google-calendar",
        include_bytes!("../../assets/services/google-calendar.png"),
    ),
    (
        "pagerduty",
        include_bytes!("../../assets/services/pagerduty.png"),
    ),
    (
        "google-contacts",
        include_bytes!("../../assets/services/google-contacts.png"),
    ),
    (
        "hubspot",
        include_bytes!("../../assets/services/hubspot.png"),
    ),
    ("front", include_bytes!("../../assets/services/front.png")),
    ("x", include_bytes!("../../assets/services/x.png")),
    ("xero", include_bytes!("../../assets/services/xero.png")),
];
