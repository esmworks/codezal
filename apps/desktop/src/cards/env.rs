//! The folder's card: its branch, how many lines it changed since the last commit, and the ways into the changes,
//! the commit box and a terminal. Its numbers are the Changes tab's own, so the two never disagree.

use rune::{El, Icon, Tx, col, el, icon, row, text};
use session_view::palette::Pal;

use super::{State, card, rule, style, title};
use crate::host::Host;
use crate::panel::{self, Tab};
use crate::{icons, words};

pub fn view(s: &Host, p: &Pal) -> El {
    let c = &s.panel.changes;
    let git = c.git != Some(false);
    let branch = if c.git == Some(true) && !c.branch.is_empty() {
        c.branch.clone()
    } else if c.git == Some(false) {
        words::no_git().to_owned()
    } else {
        String::new()
    };
    let worktree = s.worktree.here.is_some();
    let mut place = row()
        .key("env-branch")
        .w_full()
        .px(14.0)
        .pb(10.0)
        .gap(7.0)
        .center_y()
        .child(el().w(6.0).h(6.0).radius(3.0).fill(if c.git == Some(true) {
            p.success
        } else {
            p.faint
        }))
        .child(
            text(short_branch(&branch))
                .font(style(14.0, 400.0))
                .color(p.faint)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    // In a worktree the branch opens the menu that finishes it (merge, keep, throw away, ask to commit).
    if worktree {
        place = place
            .child(
                text(words::worktree_badge())
                    .font(style(12.0, 400.0))
                    .color(p.faint),
            )
            .child(icon(&icons::CHEVRON_DOWN, 12.0).color(p.faint))
            .hover(p.hover)
            .on_press_tx(crate::worktree::menu);
    }
    let mut body = Vec::new();
    if !s.cards.env_shut {
        let mut actions = col().w_full().py(6.0);
        if git {
            let (added, removed) = c.totals();
            let counts = (added + removed > 0).then(|| {
                row()
                    .gap(6.0)
                    .child(
                        text(format!("+{added}"))
                            .font(style(14.0, 400.0))
                            .color(p.success),
                    )
                    .child(
                        text(format!("−{removed}"))
                            .font(style(14.0, 400.0))
                            .color(p.danger),
                    )
            });
            actions = actions
                .child(action(
                    p,
                    "env-changes",
                    &icons::CHANGES,
                    words::tab_changes(),
                    counts,
                    |s, _| show_changes(s),
                ))
                .child(action(
                    p,
                    "env-commit",
                    &icons::COMMIT,
                    words::commit_now(),
                    None,
                    |s, tx| {
                        show_changes(s);
                        s.panel.changes.composing = true;
                        tx.focus("commit-message", false);
                    },
                ));
        }
        actions = actions.child(action(
            p,
            "env-terminal",
            &icons::TERMINAL,
            words::open_in_terminal(),
            None,
            panel::toggle_terminal,
        ));
        body.push(rule(p));
        body.push(actions);
    }
    card(
        p,
        "env",
        vec![title(p, words::environment())],
        Some(place),
        s.cards.env_shut,
        |c: &mut State| c.env_shut = !c.env_shut,
        body,
    )
}

/// A branch name for the card: a long one keeps its start and its ending.
fn short_branch(name: &str) -> String {
    const MAX: usize = 22;
    let len = name.chars().count();
    if len <= MAX {
        return name.to_owned();
    }
    let head: String = name.chars().take(12).collect();
    let tail: String = name.chars().skip(len - 6).collect();
    format!("{head}…{tail}")
}

fn show_changes(s: &mut Host) {
    let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
    s.panel.show(Tab::Changes, &cwd, wake.as_ref());
}

fn action(
    p: &Pal,
    key: &str,
    glyph: &'static Icon,
    label: &str,
    meta: Option<El>,
    go: fn(&mut Host, &mut Tx),
) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .hover(p.hover)
        .child(icon(glyph, 15.0).color(p.muted))
        .child(
            text(label.to_owned())
                .font(style(14.0, 400.0))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(meta)
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            go(s, tx);
            tx.instant();
        })
}
