//! The bar a subagent's page has in place of the composer: a subagent takes no messages, so one quiet line says
//! how it stands, how long it has run, its kind and its model, and leads back to its chat (`Esc`).

use rune::{El, TextStyle, Tx, col, el, icon, row, text};
use rune_theme_opencode::icons as ic;
use session_view::focus::FocusExt;
use session_view::palette::Pal;
use session_view::style::{INSTANT, activity_ring_sized};

use super::{Child, Stands};
use crate::host::Host;
use crate::words::pick;

const BAR: TextStyle = TextStyle::new(12.0, 440.0).lh(16.0);
/// The time alone keeps its figures one width, so it does not shift as it counts; on names the same setting
/// widens a hyphen.
const TIME: TextStyle = BAR.features("\"tnum\"");
const BACK: TextStyle = TextStyle::new(13.0, 530.0).lh(20.0);

/// What stands in the composer's place on subagent `call`'s page. A question the chat's agent asks, for the
/// subagent too, still shows there, so a subagent that waits for leave is not left waiting unseen.
pub fn dock(s: &Host, p: &Pal, call: &str) -> El {
    let asks = session_view::dock::DockHost::dock_pending(s, s.session_id());
    if !asks.is_empty() {
        return session_view::composer::dock(s, p);
    }
    let Some(child) = super::child(s, call) else {
        return el();
    };
    col()
        .key("subagent-status")
        .w_full()
        .min_w(0.0)
        .center()
        .px(16.0)
        .pb(16.0)
        .child(bar(s, p, child))
}

fn bar(s: &Host, p: &Pal, child: &Child) -> El {
    let words = |t: String| text(t).font(BAR).color(p.faint).single_line();
    let dot = |n: usize| words("\u{b7}".into()).key(format!("dot-{n}"));
    let mut parts: Vec<El> = Vec::new();
    let (mark, status): (El, Option<&str>) = match child.stands {
        Stands::Runs => (
            activity_ring_sized(p, 16.0),
            Some(pick("Çalışıyor", "Running")),
        ),
        Stands::Done => (
            icon(&ic::CHECK, 14.0).color(p.icon_muted),
            Some(pick("Bitti", "Done")),
        ),
        Stands::Failed => (
            icon(&ic::OUTLINE_XMARK, 14.0).color(p.icon_muted),
            Some(pick("Başarısız", "Failed")),
        ),
        Stands::Behind => (
            icon(&crate::icons::BOT, 14.0).color(p.icon_muted),
            Some(pick("Arka planda", "In the background")),
        ),
    };
    if let Some(st) = status {
        parts.push(words(st.to_owned()).key("status"));
    }
    // A subagent in the background has no end of its own to count to.
    if child.stands != Stands::Behind {
        let end = child.ended.unwrap_or(s.now_ms);
        let ms = (end - child.started).max(0);
        parts.push(session_view::subagent_card::run_time(
            "bar-time".into(),
            ms,
            TIME,
            p.faint,
        ));
    }
    if let Some(a) = child.agent.as_deref().filter(|a| !a.is_empty()) {
        parts.push(words(agent_name(a)).key("agent"));
    }
    if let Some(m) = child.model.as_deref().filter(|m| !m.is_empty()) {
        parts.push(
            words(m.to_owned())
                .key("model")
                .truncate()
                .shrink()
                .min_w(40.0),
        );
    }
    let mut summary = row()
        .key("summary")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .gap(6.0)
        .center_y()
        .clip_fade_linear(0.0, 0.0, 18.0, 0.0);
    for (n, part) in parts.into_iter().enumerate() {
        if n > 0 {
            summary = summary.child(dot(n));
        }
        summary = summary.child(part);
    }
    row()
        .key("subagent-bar")
        .w_full()
        .min_w(0.0)
        .max_w(session_view::style::dock_w())
        .h(32.0)
        .pl(12.0)
        .pr(6.0)
        .gap(8.0)
        .center_y()
        .fill(p.bg_base)
        .child(
            el().key("status-icon")
                .size(16.0, 16.0)
                .center()
                .child(mark),
        )
        .child(summary)
        .child(back_button(p))
}

/// "General-purpose agent", as the chat's row names it.
fn agent_name(agent: &str) -> String {
    opencode_i18n::t!(
        "ui.timeline.subagent.name",
        name = opencode_kit::model::capitalize(agent)
    )
    .to_owned()
}

fn back_button(p: &Pal) -> El {
    let label = pick("Ana sohbet", "Main chat");
    row()
        .key("back")
        .role("button")
        .label(label.to_owned())
        .h(24.0)
        .px(6.0)
        .gap(6.0)
        .center_y()
        .radius(4.0)
        .focus_default(p)
        .hover(p.hover)
        .hover_motion(INSTANT, INSTANT)
        .child(text(label).font(BACK).color(p.faint))
        .child(keycap(p, "Esc"))
        .on_press_tx(|s: &mut Host, tx: &mut Tx| {
            super::back(s);
            tx.instant();
        })
}

fn keycap(p: &Pal, key: &str) -> El {
    el().key("esc")
        .h(18.0)
        .px(5.0)
        .center()
        .radius(4.0)
        .border(1.0, p.border_muted)
        .child(
            text(key.to_owned())
                .font(TextStyle::new(11.0, 500.0).lh(14.0))
                .color(p.faint),
        )
}
