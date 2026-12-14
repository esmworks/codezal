//! The model list that opens from the composer's model button: a search over every model the connected providers
//! offer, the recent picks and the providers down the left with how many models each has, the models of the lit
//! one on the right with the context window codezal knows for them, and a way to the provider settings.
//!
//! The list comes from `_codezal/models`, which asks each connected provider for its models once and keeps them,
//! so the menu codezal offers with a session lists them too after a pick.
//!
//! On the home screen the other agents whose programs are here are listed too, each with the models its last
//! session offered: a pick there starts the new chat on that agent with that model. One whose models are not known
//! yet is started on its own for a moment as the list opens, to learn them. A chat stays on the agent it
//! started on, so its list holds only that agent's models.

use rune::{Align, El, Side, TextEdit, Tx, col, el, icon, row, text, text_input};
use serde_json::Value;
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::host::Host;
use crate::settings::view::style;
use crate::{choices, icons, words};

const PANEL_W: f32 = 580.0;
const PANEL_H: f32 = 330.0;
const GROUPS_W: f32 = 200.0;
/// How many picks the recent group keeps.
const RECENT: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// `provider::model`, what the session is set to.
    pub value: String,
    pub id: String,
    pub name: Option<String>,
    pub window: Option<u64>,
}

impl Model {
    fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || crate::settings::fold(&self.id).contains(query)
            || self
                .name
                .as_deref()
                .is_some_and(|n| crate::settings::fold(n).contains(query))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub models: Vec<Model>,
    /// Why its models could not be listed.
    pub error: Option<String>,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub search: TextEdit,
    /// The group lit on the left: none for the recent picks, else a provider's id.
    pub group: Option<String>,
    /// Codezal's providers and their models.
    pub list: Option<Vec<Provider>>,
    pub loading: bool,
    pub error: Option<String>,
    /// The other agents to offer, by name and title, read when the list opens on the home screen.
    pub agents: Vec<(String, String)>,
    /// A model picked on the home screen for an agent whose session was not there yet: set once it is.
    pub wanted: Option<String>,
    /// By agent name, why its models could not be learnt, as when it is signed out; not asked again until the
    /// next start.
    pub unknown: std::collections::HashMap<String, String>,
}

/// Reads what `_codezal/models` gives.
pub fn read(v: &Value) -> Vec<Provider> {
    v["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p["providerId"].as_str()?.to_owned();
            Some(Provider {
                name: p["name"].as_str().unwrap_or(&id).to_owned(),
                models: p["models"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| {
                        Some(Model {
                            value: m["value"].as_str()?.to_owned(),
                            id: m["id"].as_str().unwrap_or_default().to_owned(),
                            name: m["name"].as_str().map(str::to_owned),
                            window: m["contextWindow"].as_u64(),
                        })
                    })
                    .collect(),
                error: p["error"].as_str().map(str::to_owned),
                id,
            })
        })
        .collect()
}

/// The model the composer's session runs with.
fn current(s: &Host) -> Option<String> {
    choices::current(s)
        .and_then(|(_, c)| c.model.as_ref())
        .map(|m| m.current.clone())
}

/// Opens the list, or closes it when it is open.
pub fn toggle(s: &mut Host, tx: &mut Tx) {
    if s.models.open {
        close(s, tx);
        return;
    }
    if !s.fresh() && choices::current(s).is_none() {
        return;
    }
    s.models.agents = other_agents();
    let names: Vec<String> = s.models.agents.iter().map(|(n, _)| n.clone()).collect();
    for name in names {
        learn(s, &name);
    }
    let st = &mut s.models;
    st.open = true;
    st.search = TextEdit::new("");
    st.search.focused = true;
    // The group that holds the model in use, else the recent picks.
    st.group = None;
    // Another agent lists its models only in a session's options, by its own names; Codezal's providers are
    // asked of Codezal's own agent, which always runs.
    if s.models.list.is_none() && !s.models.loading {
        s.models.loading = true;
        s.models.error = None;
        s.ask(Ask::Models);
    }
    light_current(s);
    tx.focus("model-search", false);
    tx.instant();
}

pub fn close(s: &mut Host, tx: &mut Tx) {
    s.models.open = false;
    s.models.search.focused = false;
    tx.focus("prompt", false);
    tx.instant();
}

/// Lights the group of the model in use: the recent picks first when it is Codezal's, else its agent's group.
fn light_current(s: &mut Host) {
    if s.chat_agent.is_none() && !recent(s).is_empty() {
        return;
    }
    let now = current(s);
    let all = sources(s);
    let ours = |g: &&Group| g.agent == s.chat_agent;
    s.models.group = all
        .iter()
        .filter(ours)
        .find(|g| g.models.iter().any(|m| Some(&m.value) == now.as_ref()))
        .or_else(|| all.iter().find(ours))
        .or_else(|| all.first())
        .and_then(|g| g.id.clone());
}

/// The other agents whose programs are here to start. Finding a program walks the `PATH`, so this is read when
/// the list opens rather than as it is drawn.
fn other_agents() -> Vec<(String, String)> {
    crate::agents::choices()
        .into_iter()
        .filter(|c| c.installed && c.broken.is_none())
        .filter_map(|c| Some((c.name?, c.title)))
        .collect()
}

/// Starts agent `name` on its own to learn its models, when they are not known, it was not tried this run, and it
/// is not the agent of new chats, whose own session tells them.
fn learn(s: &mut Host, name: &str) {
    let tells = s.chat_agent.as_deref() == Some(name);
    if tells
        || s.cwd.is_empty()
        || s.record.models.contains_key(name)
        || s.models.unknown.contains_key(name)
    {
        return;
    }
    let Some(wake) = s.waker.clone() else { return };
    let cwd = s.cwd.clone();
    s.pool.probe(name, crate::agents::launch(name), &cwd, wake);
}

/// Agent `name`'s group: the models its session open now offers, else the ones its last session did.
fn agent_group(s: &Host, name: &str, title: &str) -> Group {
    let live = choices::current(s)
        .filter(|_| s.chat_agent.as_deref() == Some(name))
        .and_then(|(_, c)| c.model.as_ref())
        .map(|m| m.options.clone());
    let models = live
        .or_else(|| s.record.models.get(name).cloned())
        .unwrap_or_default()
        .into_iter()
        .map(|(value, label)| Model {
            id: value.clone(),
            value,
            name: Some(label),
            window: None,
        })
        .collect();
    Group {
        id: Some(format!("agent:{name}")),
        agent: Some(name.to_owned()),
        name: title.to_owned(),
        models,
        error: None,
    }
}

/// The groups there are to pick from, before the recent picks and the search: Codezal's providers, then the other
/// agents. In a started chat a pick of another agent's moves the chat there (see [`crate::handoff`]).
fn sources(s: &Host) -> Vec<Group> {
    let mut out: Vec<Group> = s
        .models
        .list
        .iter()
        .flatten()
        .map(|p| Group {
            id: Some(p.id.clone()),
            agent: None,
            name: p.name.clone(),
            models: p.models.clone(),
            error: p.error.clone(),
        })
        .collect();
    let own_title = |name: &str| {
        s.peer()
            .filter(|p| !p.codezal)
            .map_or_else(|| name.to_owned(), |p| p.title.clone())
    };
    for (name, title) in &s.models.agents {
        out.push(agent_group(s, name, title));
    }
    // The chat's agent is offered even when it is not among those found, as one `--agent` names.
    if let Some(name) = &s.chat_agent
        && !s.models.agents.iter().any(|(n, _)| n == name)
    {
        out.push(agent_group(s, name, &own_title(name)));
    }
    out
}

/// Sets the session opened ahead to the model picked for it before it was there. Another agent's is set only to
/// a model it offers, since the list it was picked from is the one its last session gave.
pub fn apply_wanted(s: &mut Host, session: &str) {
    let Some(value) = s.models.wanted.take() else {
        return;
    };
    let other = s.chat_agent.is_some();
    let Some(m) = choices::current_mut(s, session).and_then(|c| c.model.as_mut()) else {
        return;
    };
    if m.current == value || (other && !m.options.iter().any(|(v, _)| *v == value)) {
        return;
    }
    let previous = std::mem::replace(&mut m.current, value.clone());
    choices::set(s, session, "model", &value, &previous);
}

/// The answer to [`Ask::Models`].
pub fn listed(s: &mut Host, result: Result<Value, String>) {
    s.models.loading = false;
    match result {
        Ok(v) => {
            s.models.list = Some(read(&v));
            s.models.error = None;
            light_current(s);
        }
        Err(e) => s.models.error = Some(e),
    }
}

/// The settings changed which providers have keys: the list is read again when it next opens.
pub fn forget(s: &mut Host) {
    s.models.list = None;
}

/// The recent picks still offered, newest first. They are Codezal's.
fn recent(s: &Host) -> Vec<&Model> {
    let Some(list) = s.models.list.as_ref() else {
        return Vec::new();
    };
    s.settings
        .prefs
        .recent_models
        .iter()
        .filter_map(|v| list.iter().flat_map(|p| &p.models).find(|m| m.value == *v))
        .collect()
}

/// A group on the left: the recent picks, one of Codezal's providers, or another agent.
struct Group {
    /// Its key: none for the recent picks, a provider's id, or `agent:` and an agent's name.
    id: Option<String>,
    /// The agent its models run on; `None` for Codezal's own.
    agent: Option<String>,
    name: String,
    models: Vec<Model>,
    error: Option<String>,
}

/// The groups with the models the search leaves.
fn groups(s: &Host, query: &str) -> Vec<Group> {
    let mut out = Vec::new();
    let recent: Vec<Model> = recent(s)
        .into_iter()
        .filter(|m| m.matches(query))
        .cloned()
        .collect();
    if !recent.is_empty() {
        out.push(Group {
            id: None,
            agent: None,
            name: words::recent_models().to_owned(),
            models: recent,
            error: None,
        });
    }
    for mut g in sources(s) {
        g.models.retain(|m| m.matches(query));
        // A search leaves out the groups with nothing it found.
        if !query.is_empty() && g.models.is_empty() {
            continue;
        }
        out.push(g);
    }
    out
}

/// The lit group: the one picked when the search leaves it, else the first.
fn lit(s: &Host, groups: &[Group]) -> usize {
    groups
        .iter()
        .position(|g| g.id == s.models.group)
        .unwrap_or(0)
}

/// Sets the composer's session to `value` of `agent` (Codezal's own for `None`), and keeps one of Codezal's among
/// the recent picks. On the home screen a pick of another agent's moves the new chat there and keeps that agent
/// for the next ones; in a started chat it moves the chat there. An empty `value` only moves it.
fn pick(s: &mut Host, agent: Option<String>, value: String, tx: &mut Tx) {
    if agent == s.chat_agent {
        match choices::current(s) {
            Some((session, c)) if !value.is_empty() => {
                let session = session.to_owned();
                let previous = c
                    .model
                    .as_ref()
                    .map(|m| m.current.clone())
                    .unwrap_or_default();
                if previous != value {
                    if let Some(m) =
                        choices::current_mut(s, &session).and_then(|c| c.model.as_mut())
                    {
                        m.current = value.clone();
                    }
                    choices::set(s, &session, "model", &value, &previous);
                }
            }
            Some(_) => {}
            // No session could be opened for it here, as when it was signed out: picking tries again.
            None if s.fresh() => {
                s.models.wanted = (!value.is_empty()).then(|| value.clone());
                crate::alert::clear(s);
                s.choices.stale = true;
                // One that stopped is started again.
                s.ensure_agent();
            }
            None => return,
        }
    } else if !s.on_home() {
        if let Err(why) = crate::handoff::start(s, agent.clone(), value.clone()) {
            crate::notify::problem(s, crate::alert::words::cannot_switch_agent(), &why);
            close(s, tx);
            return;
        }
    } else {
        if let Some(name) = &agent
            && let Err(why) = crate::agents::launch(name)
        {
            crate::notify::problem(s, crate::alert::words::cannot_switch_agent(), &why);
            close(s, tx);
            return;
        }
        s.settings.prefs.agent = agent.clone();
        s.use_agent(agent.clone());
        s.models.wanted = (!value.is_empty()).then(|| value.clone());
    }
    if agent.is_none() && !value.is_empty() {
        let recent = &mut s.settings.prefs.recent_models;
        recent.retain(|v| *v != value);
        recent.insert(0, value);
        recent.truncate(RECENT);
    }
    s.settings.save();
    close(s, tx);
}

fn group_row(p: &Pal, g: &Group, lit: bool, holds_current: bool) -> El {
    let id = g.id.clone();
    let key = format!("models-group-{}", g.id.as_deref().unwrap_or("recent"));
    let mut item = row()
        .key(key)
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .radius(8.0)
        .center_y()
        .hover(p.hover)
        .child(
            text(g.name.clone())
                .font(style(13.0, if lit { 500.0 } else { 400.0 }))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(holds_current.then(|| icon(&icons::CHECK, 13.0).color(p.muted)))
        .child(
            text(g.models.len().to_string())
                .font(style(12.0, 400.0))
                .color(p.faint),
        )
        .child(icon(&icons::CHEVRON_RIGHT, 12.0).color(p.faint))
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            s.models.group = id.clone();
            tx.instant();
        });
    if lit {
        item = item.fill(p.hover);
    }
    item
}

fn tag(p: &Pal, label: String) -> El {
    row()
        .h(22.0)
        .px(7.0)
        .radius(6.0)
        .center_y()
        .border(1.0, p.border)
        .child(text(label).font(style(11.5, 400.0)).color(p.muted))
}

fn model_row(p: &Pal, m: &Model, agent: &Option<String>, current: bool) -> El {
    let value = m.value.clone();
    let agent = agent.clone();
    let mut item = row()
        .key(format!("model-{}", m.value))
        .w_full()
        .h(33.0)
        .px(12.0)
        .gap(8.0)
        .radius(8.0)
        .center_y()
        .hover(p.hover)
        .child(
            text(m.label().to_owned())
                .font(style(13.0, 400.0))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(m.window.map(|w| tag(p, words::tokens(w))))
        .child(
            el().w(16.0)
                .center()
                .children(current.then(|| icon(&icons::CHECK, 14.0).color(p.text))),
        )
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| pick(s, agent.clone(), value.clone(), tx));
    if current {
        item = item.fill(p.hover);
    }
    item
}

/// The row of an agent whose models are not known yet, which starts the new chat on it.
fn start_row(p: &Pal, agent: &str, title: &str) -> El {
    let name = agent.to_owned();
    row()
        .key(format!("model-start-{agent}"))
        .w_full()
        .h(33.0)
        .px(12.0)
        .gap(8.0)
        .radius(8.0)
        .center_y()
        .hover(p.hover)
        .child(
            text(words::start_with(title))
                .font(style(13.0, 400.0))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(icon(&icons::CHEVRON_RIGHT, 12.0).color(p.faint))
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
            pick(s, Some(name.clone()), String::new(), tx)
        })
}

fn note(p: &Pal, said: &str) -> El {
    text(said.to_owned())
        .font(style(13.0, 400.0).lh(19.0))
        .color(p.faint)
        .wrap()
        .w_full()
        .padding(12.0)
}

fn scroll(key: &str, child: El) -> El {
    el().key(key.to_owned())
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .child(child)
}

/// The list over the window, under the model button, while it is open.
/// The panel, sized down to fit a small `window` (its width and height).
pub fn overlay(s: &Host, p: &Pal, window: (f32, f32)) -> Vec<El> {
    if !s.models.open {
        return Vec::new();
    }
    let query = crate::settings::fold(s.models.search.text.trim());
    let all = groups(s, &query);
    let at = lit(s, &all);
    let now = current(s);
    let shown = all.get(at);
    let search = row()
        .key("models-search")
        .w_full()
        .h(40.0)
        .px(14.0)
        .gap(9.0)
        .center_y()
        .child(icon(&icons::SEARCH, 15.0).color(p.faint))
        .child(
            text_input(&s.models.search, style(13.5, 400.0))
                .key("model-search")
                .single_line()
                .label(words::search_models())
                .placeholder(words::search_models(), p.faint)
                .color(p.text)
                .on_edit(|s: &mut Host| &mut s.models.search)
                .on_escape(close)
                // Enter takes the first model the search shows.
                .on_submit(|s: &mut Host, tx: &mut Tx| {
                    let query = crate::settings::fold(s.models.search.text.trim());
                    let groups = groups(s, &query);
                    let first = groups
                        .get(lit(s, &groups))
                        .and_then(|g| g.models.first().map(|m| (g.agent.clone(), m.value.clone())));
                    if let Some((agent, value)) = first {
                        pick(s, agent, value, tx);
                    }
                })
                .grow(1.0)
                .min_w(0.0),
        )
        .children(shown.map(|g| {
            text(g.models.len().to_string())
                .font(style(12.0, 400.0))
                .color(p.faint)
        }));
    let left = col()
        .w_full()
        .gap(2.0)
        .padding(6.0)
        .children(all.iter().enumerate().map(|(i, g)| {
            let holds =
                g.agent == s.chat_agent && g.models.iter().any(|m| Some(&m.value) == now.as_ref());
            group_row(p, g, i == at, holds)
        }));
    // Loading and its failure are of Codezal's providers, said while one of them, or nothing yet, is lit.
    let codezal = shown.is_none_or(|g| g.agent.is_none());
    let right = match shown {
        _ if codezal && s.models.list.is_none() && s.models.error.is_some() => {
            note(p, s.models.error.as_deref().unwrap_or_default())
        }
        _ if codezal && s.models.loading => note(p, words::loading_models()),
        None => note(p, words::no_matching_model()),
        Some(g) if g.models.is_empty() => match &g.agent {
            Some(name) if s.pool.probes.contains_key(name) => note(p, words::loading_models()),
            // Why they could not be learnt, as a sign-in it needs, over the way to start a chat on it anyway.
            Some(name) => col()
                .w_full()
                .children(s.models.unknown.get(name).map(|why| note(p, why)))
                .child(
                    col()
                        .w_full()
                        .padding(6.0)
                        .child(start_row(p, name, &g.name)),
                ),
            _ => note(p, g.error.as_deref().unwrap_or(words::no_matching_model())),
        },
        Some(g) => {
            let ours = g.agent == s.chat_agent;
            col().w_full().gap(2.0).padding(6.0).children(
                g.models
                    .iter()
                    .map(|m| model_row(p, m, &g.agent, ours && Some(&m.value) == now.as_ref())),
            )
        }
    };
    let body = row()
        .key("models-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            el().w(GROUPS_W)
                .h_full()
                .min_h(0.0)
                .border_sides([0.0, 1.0, 0.0, 0.0], p.border_muted)
                .child(scroll("models-groups", left)),
        )
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .h_full()
                .min_h(0.0)
                .child(scroll("models-list", right)),
        );
    let connected = s.models.list.as_ref().map_or(0, Vec::len);
    let foot = row()
        .key("models-foot")
        .w_full()
        .h(38.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .child(
            row()
                .key("models-manage")
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .radius(8.0)
                .center_y()
                .hover(p.hover)
                .child(icon(&icons::SETTINGS, 14.0).color(p.muted))
                .child(
                    text(words::manage_models().to_owned())
                        .font(style(13.0, 400.0))
                        .color(p.text),
                )
                .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                    close(s, tx);
                    crate::settings::open_at(s, crate::settings::Page::Connection, tx);
                }),
        )
        .child(el().grow(1.0))
        .children((connected > 0).then(|| {
            text(words::providers_connected(connected))
                .font(style(12.5, 400.0))
                .color(p.faint)
                .pr(6.0)
        }));
    let rule = || el().w_full().h(1.0).fill(p.border_muted);
    let panel = col()
        .key("models")
        .w(PANEL_W.min(window.0 - 32.0))
        .h(PANEL_H.min(window.1 * 0.6))
        .radius(12.0)
        .fill(p.layer2)
        .border(1.0, p.border)
        .shadow(4.0, 18.0, p.shadow)
        .clip_rounded(12.0)
        .child(search)
        .child(rule())
        .child(body)
        .child(rule())
        .child(foot)
        .anchored_fit("composer-model", Side::Bottom, Align::End, 6.0);
    // A press anywhere else closes it.
    let scrim = el()
        .key("models-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press_tx(close);
    vec![scrim, panel]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_models_codezal_lists_are_read_with_their_windows() {
        let v = json!({"providers": [
            {"providerId": "go", "name": "OpenCode Go", "models": [
                {"value": "go::glm-5.1", "id": "glm-5.1", "name": null, "contextWindow": 202800},
                {"value": "go::kimi", "id": "kimi", "name": "Kimi"}
            ]},
            {"providerId": "x", "name": "xAI", "models": [], "error": "no key yet"}
        ], "current": "go::glm-5.1"});
        let list = read(&v);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].models[0].window, Some(202_800));
        assert_eq!(list[0].models[1].label(), "Kimi");
        assert_eq!(list[0].models[1].window, None);
        assert_eq!(list[1].error.as_deref(), Some("no key yet"));
    }

    fn options(current: &str, values: &[&str]) -> choices::Choices {
        choices::Choices {
            model: Some(crate::settings::model::Choice {
                id: "model".into(),
                current: current.into(),
                options: values
                    .iter()
                    .map(|v| ((*v).into(), v.to_uppercase()))
                    .collect(),
            }),
            ..Default::default()
        }
    }

    fn ids(s: &Host) -> Vec<String> {
        groups(s, "").into_iter().filter_map(|g| g.id).collect()
    }

    #[test]
    fn every_agent_is_offered_on_the_home_screen_and_in_a_chat() {
        let mut s = Host::for_test("/p");
        s.settings.prefs.recent_models.clear();
        s.models.list = Some(read(&json!({"providers": [
            {"providerId": "go", "name": "Go", "models": [{"value": "go::glm", "id": "glm"}]}
        ]})));
        s.models.agents = vec![
            ("claude".into(), "Claude".into()),
            ("gemini".into(), "Gemini".into()),
        ];
        s.record
            .keep_models("claude", vec![("opus".into(), "Opus".into())]);
        assert_eq!(ids(&s), ["go", "agent:claude", "agent:gemini"]);
        let all = groups(&s, "");
        assert_eq!(all[1].models[0].value, "opus");
        assert_eq!(all[1].agent.as_deref(), Some("claude"));
        assert!(all[2].models.is_empty());
        // A search leaves out an agent with no models it found.
        assert_eq!(groups(&s, "opus").len(), 1);

        // A started chat offers everything too, a pick elsewhere moving it; its own agent's models are the ones
        // its session offers now.
        s.session = Some("c1".into());
        s.chat_agent = Some("claude".into());
        s.choices.open = Some(("c1".into(), options("sonnet", &["sonnet", "haiku"])));
        assert_eq!(ids(&s), ["go", "agent:claude", "agent:gemini"]);
        assert_eq!(groups(&s, "")[1].models.len(), 2);
        s.chat_agent = None;
        assert_eq!(ids(&s), ["go", "agent:claude", "agent:gemini"]);
    }

    #[test]
    fn a_model_picked_before_the_session_is_set_only_when_offered() {
        let mut s = Host::for_test("/p");
        s.chat_agent = Some("claude".into());
        s.choices.ahead = choices::Ahead::Ready {
            session: "a1".into(),
            cwd: "/p".into(),
            choices: Box::new(options("small", &["small", "big"])),
        };
        s.models.wanted = Some("big".into());
        apply_wanted(&mut s, "a1");
        assert_eq!(current(&s).as_deref(), Some("big"));
        assert!(s.models.wanted.is_none());
        // One the last list had and this session does not offer is let go.
        s.models.wanted = Some("gone".into());
        apply_wanted(&mut s, "a1");
        assert_eq!(current(&s).as_deref(), Some("big"));
        assert!(s.models.wanted.is_none());
    }

    #[test]
    fn a_search_finds_a_model_by_its_id_or_name_without_marks() {
        let m = Model {
            value: "go::deepseek-v4.1-flash".into(),
            id: "deepseek-v4.1-flash".into(),
            name: Some("DeepSeek V4.1 Flash".into()),
            window: None,
        };
        assert!(m.matches(""));
        assert!(m.matches(&crate::settings::fold("FLASH")));
        assert!(m.matches(&crate::settings::fold("deepseek v4")));
        assert!(!m.matches("glm"));
    }
}
