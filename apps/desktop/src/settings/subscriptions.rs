//! Connection › Subscriptions: the agents the window can drive instead of Codezal's own. A subscription runs the
//! vendor's own program, signed in with that program's login, so the plan the person pays for is what is used;
//! Codezal signs in to nothing itself. The config file's other agents are listed after them.

use rune::{El, Tx};
use session_view::palette::Pal;

use super::view::{button, line, note, section, value};
use super::words;
use crate::agents::Choice;
use crate::host::Host;

fn about(c: &Choice) -> String {
    if let Some(why) = &c.broken {
        return why.clone();
    }
    match (c.subscription, c.installed) {
        (Some(s), true) => words::signs_in_with(s.via),
        (Some(s), false) => words::not_installed(s.via, s.install, s.sign_in),
        (None, true) => words::agent_of_config().to_owned(),
        (None, false) => words::program_missing().to_owned(),
    }
}

fn row(p: &Pal, c: &Choice, current: bool) -> El {
    let key = c.name.clone().unwrap_or_default();
    let control = if current {
        value(p, words::in_use())
    } else if c.installed && c.broken.is_none() {
        let name = c.name.clone();
        button(p, &format!("use-{key}"), words::use_it()).on_press_tx(
            move |s: &mut Host, tx: &mut Tx| crate::agents::switch(s, name.clone(), tx),
        )
    } else {
        rune::el()
    };
    line(
        p,
        &format!("agent-{key}"),
        &c.title,
        Some(&about(c)),
        control,
    )
}

/// The subscriptions and other agents, with Codezal's own to go back to while another is in use.
pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let st = &s.settings.connection;
    let current = s.agent_name.as_deref();
    let mut out = Vec::new();
    let (subs, others): (Vec<&Choice>, Vec<&Choice>) =
        st.agents.iter().partition(|c| c.subscription.is_some());
    let mut rows: Vec<El> = subs
        .iter()
        .map(|c| row(p, c, c.name.as_deref() == current))
        .collect();
    if current.is_some() {
        rows.push(line(
            p,
            "agent-codezal",
            "Codezal",
            Some(words::codezal_own()),
            button(p, "use-codezal", words::use_it())
                .on_press_tx(|s: &mut Host, tx: &mut Tx| crate::agents::switch(s, None, tx)),
        ));
    }
    out.push(section(p, "subscriptions", words::subscriptions(), rows));
    if !others.is_empty() {
        let rows = others
            .iter()
            .map(|c| row(p, c, c.name.as_deref() == current))
            .collect();
        out.push(section(p, "agents", words::other_agents(), rows));
    }
    // Codezal's providers are asked of Codezal's own agent; another has none of them to list.
    if current.is_some() {
        out.push(note(p, words::providers_on_codezal()));
    }
    out
}
