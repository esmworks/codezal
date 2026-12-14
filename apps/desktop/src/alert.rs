//! What keeps the open chat, or the home screen's next one, from working: its session could not be opened, its agent
//! stopped, or the agent it was moving to could not take it. It is said in a strip of its own above the composer,
//! where it stays until it is dismissed, tried again or the window moves to another chat, so the composer is left
//! for what is being written. A failure of one click is said in a card in the window's corner instead (see
//! [`crate::notify::problem`]).

pub mod words;

use rune::{El, Tx, el, icon, row, text};
use session_view::palette::Pal;

use crate::host::Host;
use crate::icons;
use crate::settings::view::{button, style};

/// What trying again does.
#[derive(Clone, Debug, PartialEq)]
pub enum Retry {
    /// Opens chat `session` again, starting its agent if it stopped.
    Open { session: String, cwd: String },
    /// Opens the home screen's session ahead again.
    Prepare,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub why: String,
    pub retry: Option<Retry>,
}

#[derive(Default)]
pub struct State {
    pub shown: Option<Alert>,
}

/// Says why the open chat cannot go on; trying again opens it anew when there is one to open.
pub fn chat(s: &mut Host, why: String) {
    let retry = s.session.clone().map(|session| Retry::Open {
        session,
        cwd: s.cwd.clone(),
    });
    s.alert.shown = Some(Alert { why, retry });
}

/// Says why the home screen's session could not be opened ahead, as when its agent is signed out.
pub fn home(s: &mut Host, why: String) {
    s.alert.shown = Some(Alert {
        why,
        retry: Some(Retry::Prepare),
    });
}

/// Says `why` with nothing to try again: what failed gave its message back to the composer, and sending it tries anew.
pub fn said(s: &mut Host, why: String) {
    s.alert.shown = Some(Alert { why, retry: None });
}

pub fn clear(s: &mut Host) {
    s.alert.shown = None;
}

/// The home screen's session was opened ahead after all, as when the settings changed since: why it could not be
/// is no longer so.
pub fn home_ready(s: &mut Host) {
    if s.alert
        .shown
        .as_ref()
        .is_some_and(|a| a.retry == Some(Retry::Prepare))
    {
        clear(s);
    }
}

fn retry(s: &mut Host) {
    let Some(alert) = s.alert.shown.take() else {
        return;
    };
    match alert.retry {
        Some(Retry::Open { session, cwd }) => s.open_session(&session, &cwd),
        Some(Retry::Prepare) => {
            s.choices.ahead = crate::choices::Ahead::None;
            s.ensure_agent();
        }
        None => {}
    }
}

/// The strip, as wide as the composer under it; `inset` is how far in from the sides the composer starts.
pub fn strip(s: &Host, p: &Pal, inset: f32) -> Option<El> {
    let alert = s.alert.shown.as_ref()?;
    let again = alert.retry.is_some().then(|| {
        button(p, "alert-retry", words::retry()).on_press_tx(|s: &mut Host, tx: &mut Tx| {
            retry(s);
            tx.instant();
        })
    });
    let close = el()
        .key("alert-close")
        .size(24.0, 24.0)
        .center()
        .radius(6.0)
        .hover(p.hover)
        .role("button")
        .label(crate::words::dismiss())
        .child(icon(&icons::X, 12.0).color(p.faint))
        .on_press_tx(|s: &mut Host, tx: &mut Tx| {
            clear(s);
            tx.instant();
        });
    Some(
        row().key("alert-dock").w_full().px(inset).pb(6.0).child(
            row()
                .key("alert")
                .w_full()
                .pl(12.0)
                .pr(8.0)
                .py(7.0)
                .gap(10.0)
                .center_y()
                .radius(10.0)
                .fill(p.danger_bg)
                .border(1.0, p.danger_border)
                .role("alert")
                .label(alert.why.clone())
                .child(icon(&icons::CIRCLE_ALERT, 15.0).color(p.danger))
                .child(
                    // How to sign in, or what the agent said, may take more than a line.
                    text(alert.why.clone())
                        .font(style(12.5, 400.0))
                        .color(p.text)
                        .wrap()
                        .max_lines(4)
                        .grow(1.0)
                        .min_w(0.0),
                )
                .children(again)
                .child(close),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_that_failed_is_tried_again_by_opening_it_anew() {
        let mut s = Host::for_test("/p");
        s.session = Some("a".into());
        chat(&mut s, "Claude Code is still loading".into());
        assert_eq!(
            s.alert.shown.as_ref().and_then(|a| a.retry.clone()),
            Some(Retry::Open {
                session: "a".into(),
                cwd: "/p".into()
            })
        );
        retry(&mut s);
        assert!(
            s.alert.shown.is_none(),
            "opening it again says anew what goes wrong"
        );
        assert_eq!(s.session.as_deref(), Some("a"));
        assert!(s.opening);
    }

    #[test]
    fn the_home_screen_s_failure_goes_once_its_session_is_opened_after_all() {
        let mut s = Host::for_test("/p");
        home(&mut s, "sign in first".into());
        s.choices.ahead = crate::choices::Ahead::Opening { cwd: "/p".into() };
        crate::choices::prepared(
            &mut s,
            None,
            "/p".into(),
            Ok(("z1".into(), serde_json::json!({}))),
        );
        assert!(s.alert.shown.is_none());
    }

    #[test]
    fn the_home_screen_s_failure_is_tried_again_by_opening_its_session_ahead_anew() {
        let mut s = Host::for_test("/p");
        s.choices.ahead = crate::choices::Ahead::Opening { cwd: "/p".into() };
        crate::choices::prepared(&mut s, None, "/p".into(), Err("sign in first".into()));
        assert_eq!(
            s.choices.ahead,
            crate::choices::Ahead::Failed { cwd: "/p".into() }
        );
        assert_eq!(
            s.alert.shown.as_ref().and_then(|a| a.retry.clone()),
            Some(Retry::Prepare)
        );
        retry(&mut s);
        assert!(s.alert.shown.is_none());
        assert_eq!(
            s.choices.ahead,
            crate::choices::Ahead::None,
            "the next frame opens it again"
        );
    }

    #[test]
    fn the_home_screen_s_failure_is_not_said_over_a_chat_opened_meanwhile() {
        let mut s = Host::for_test("/p");
        s.choices.ahead = crate::choices::Ahead::Opening { cwd: "/p".into() };
        s.session = Some("a".into());
        crate::choices::prepared(&mut s, None, "/p".into(), Err("sign in first".into()));
        assert!(s.alert.shown.is_none());
    }

    #[test]
    fn a_failure_with_no_chat_open_has_nothing_to_try_again() {
        let mut s = Host::for_test("/p");
        chat(&mut s, "sign in first".into());
        assert_eq!(s.alert.shown.as_ref().map(|a| a.retry.clone()), Some(None));
    }
}
