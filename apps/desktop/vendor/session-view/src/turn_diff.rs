//! Changed files (Settings › Preferences › Timeline): once a run ends, the files it changed, as
//! one bordered card. Its header reads a chevron, "N Changed files" and the sum of their lines
//! added and removed; pressed, the card opens to a row per file (`tools::file_card_rows`), each
//! opening to its diff. It starts shut, so a turn that changed many files ends in one line rather
//! than a list that pushes its reply out of sight. The host loads the run's diff
//! (`TimelineHost::turn_diff`); until then the header shows alone, and a failure says Diff
//! unavailable beside Retry.

use rune::{El, TextStyle, Tx, col, icon, row, rule, text};
use serde_json::Value;

use crate::TimelineHost;
use crate::focus::FocusExt;
use crate::palette::Pal;
use crate::style::HOVER_FADE;

/// What the host has of a run's diff.
pub enum State<'a> {
    Loading,
    /// The server's `FileDiff.Info` list.
    Ready(&'a [Value]),
    Failed,
}

/// "N Changed files": 14 at 530, tabular.
const TITLE: TextStyle = TextStyle::new(14.0, 530.0).lh(20.0);
/// The header's `+N -M`, the size of the title beside it.
const COUNT: TextStyle = TextStyle::new(14.0, 440.0).lh(20.0);
/// Retry: 14 at 440 in the accent.
const ACTION: TextStyle = TextStyle::new(14.0, 440.0).lh(20.0);
/// Diff unavailable: 13 at 440.
const NOTE: TextStyle = TextStyle::new(13.0, 440.0).lh(16.0);
/// The card's corners.
const RADIUS: f32 = 12.0;
/// The header's height.
const HEAD: f32 = 40.0;

/// The run that ended at message `id`, from prompt `from`, which changed `files`, `pt` under
/// the row above.
pub fn view<S: TimelineHost>(s: &S, p: &Pal, session: &str, id: &str, from: &str, files: &[String], pt: f32) -> El {
    let state = s.turn_diff(session, from);
    let diffs = match state {
        State::Ready(d) => Some(d),
        _ => None,
    };
    let count = diffs.map_or(files.len(), <[Value]>::len);
    if count == 0 {
        return col();
    }
    // The row's own disclosure (`wrap`'s `td-` → `turn-diff:`), so it glides open and shut.
    let key = format!("turn-diff:{id}");
    // Owned for the press below: the handler outlives this frame.
    let fold_key = format!("td-{id}");
    let shutting = crate::disclosure::is_shutting(s, &key);
    let open = s.expanded().contains(&key);
    let failed = matches!(state, State::Failed);
    let (adds, dels) = diffs.into_iter().flatten().fold((0, 0), |(a, d), f| (a + f["additions"].as_u64().unwrap_or(0), d + f["deletions"].as_u64().unwrap_or(0)));
    let title = opencode_i18n::plural!("ui.sessionTurn.diffs.changed", count);
    let mut toggle = row()
        .key("turn-diff-toggle")
        .h_full()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(
            icon(&rune_theme_opencode::icons::CHEVRON_RIGHT, 14.0)
                .key("chevron")
                .color(p.icon_muted)
                .mirror_in_rtl()
                .rotate(if open { std::f32::consts::FRAC_PI_2 } else { 0.0 })
                .rotate_motion(rune::Anim::INSTANT),
        )
        .child(text(title.clone()).key("title").font(TITLE.features("'tnum' 1")).color(p.text).truncate().shrink().min_w(0.0));
    if adds + dels > 0 {
        toggle = toggle.child(
            row()
                .key("changes")
                .dir(rune::Direction::Ltr)
                .gap(6.0)
                .center_y()
                .child(text(format!("+{adds}")).font(COUNT.features("'tnum' 1")).color(p.diff.add_text))
                .child(text(format!("-{dels}")).font(COUNT.features("'tnum' 1")).color(p.diff.del_text)),
        );
    }
    // Only a loaded list opens: there is nothing under the header before it.
    let ready = diffs.is_some();
    if ready {
        let (key, fold_key) = (key.clone(), fold_key.clone());
        toggle = toggle.role("button").label(title).expanded(open).focus_default(p).on_press_tx(move |s: &mut S, tx: &mut Tx| {
            crate::disclosure::press_fold(s, tx, &key, &fold_key, &fold_key, 0.0);
        });
    }
    let mut head = row().key("turn-diff-head").w_full().h(HEAD).px(12.0).gap(12.0).center_y().child(toggle);
    if ready {
        head = head.hover(p.hover.alpha(p.hover.a * 0.5)).hover_motion(HOVER_FADE, HOVER_FADE);
    }
    if failed {
        let (session, from) = (session.to_owned(), from.to_owned());
        head = head
            .child(text(opencode_i18n::t!("ui.sessionTurn.diffs.failed")).key("turn-diff-error").font(NOTE).color(p.faint).truncate().shrink().min_w(0.0))
            .child(
                text(opencode_i18n::t!("ui.sessionTurn.diffs.retry"))
                    .key("turn-diff-retry")
                    .role("button")
                    .label_static(opencode_i18n::t!("ui.sessionTurn.diffs.retry"))
                    .font(ACTION)
                    .color(p.accent)
                    .radius(4.0)
                    .focus_default(p)
                    .on_press_tx(move |s: &mut S, tx: &mut Tx| {
                        tx.instant();
                        s.retry_turn_diff(&session, &from);
                    }),
            );
    }
    let mut card = col()
        .key("session-turn-diffs")
        .w_full()
        .fill(p.bg_base)
        .border(1.0, p.border)
        .border_layout()
        .corners([RADIUS; 4])
        .clip_corners([RADIUS; 4])
        .child(head);
    if let Some(d) = diffs.filter(|_| open || shutting) {
        // Shutting, the files stay painted under the row's clip in a wrapper of no height while
        // the row springs back to the header alone.
        let metadata = serde_json::json!({ "files": d });
        let call_id = format!("turn-diff-{id}");
        let call = crate::tools::Call { id: &call_id, name: "patch", status: &opencode_kit::model::ToolStatus::Completed, input: &Value::Null, metadata: &metadata };
        let cx = crate::tools::Ctx { session, live: false, sticky: crate::style::sticky_top() };
        let body = col().key("turn-diff-files").w_full().child(rule(1.0, p.border).key("rule")).child(crate::tools::file_card_rows(s, p, cx, from, &[call]));
        card = card.child(crate::disclosure::body_slot(body, shutting && !open));
    }
    // The turn's footer follows the card (`span::tail_at`) and places its Copy by the reply's last
    // line's trimmed leading; the 4 under the card keeps Copy off its border.
    col().w_full().pt(pt).pb(4.0).child(card)
}
