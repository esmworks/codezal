//! The model list that opens from the composer's model button: a search over every model the connected providers
//! offer, the recent picks and the providers down the left with how many models each has, the models of the lit
//! one on the right with the context window codezal knows for them, and a way to the provider settings.
//!
//! The list comes from `_codezal/models`, which asks each connected provider for its models once and keeps them,
//! so the menu codezal offers with a session lists them too after a pick.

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
    pub list: Option<Vec<Provider>>,
    pub loading: bool,
    pub error: Option<String>,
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
    if choices::current(s).is_none() {
        return;
    }
    let st = &mut s.models;
    st.open = true;
    st.search = TextEdit::new("");
    st.search.focused = true;
    // The group that holds the model in use, else the recent picks.
    st.group = None;
    if s.foreign() {
        // Another agent lists its models only in the session's options, by its own names.
        s.models.list = Some(vec![agent_models(s)]);
    } else if s.models.list.is_none() && !s.models.loading {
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

/// Lights the provider of the model in use when there are no recent picks to show first.
fn light_current(s: &mut Host) {
    if !recent(s).is_empty() {
        return;
    }
    let now = current(s);
    let Some(list) = &s.models.list else { return };
    s.models.group = list
        .iter()
        .find(|p| p.models.iter().any(|m| Some(&m.value) == now.as_ref()))
        .or_else(|| list.first())
        .map(|p| p.id.clone());
}

/// The models the open chat's options offer, under the agent's name.
fn agent_models(s: &Host) -> Provider {
    let models = choices::current(s)
        .and_then(|(_, c)| c.model.as_ref())
        .map(|m| {
            m.options
                .iter()
                .map(|(value, name)| Model {
                    value: value.clone(),
                    id: value.clone(),
                    name: Some(name.clone()),
                    window: None,
                })
                .collect()
        })
        .unwrap_or_default();
    Provider {
        id: "agent".into(),
        name: s.peer.as_ref().map(|p| p.title.clone()).unwrap_or_default(),
        models,
        error: None,
    }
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

/// The recent picks still offered, newest first.
fn recent(s: &Host) -> Vec<&Model> {
    let Some(list) = &s.models.list else {
        return Vec::new();
    };
    s.settings
        .prefs
        .recent_models
        .iter()
        .filter_map(|v| list.iter().flat_map(|p| &p.models).find(|m| m.value == *v))
        .collect()
}

/// A group on the left: its id (none for the recent picks), its name, and its models the search leaves.
struct Group<'a> {
    id: Option<&'a str>,
    name: String,
    models: Vec<&'a Model>,
    error: Option<&'a str>,
}

fn groups<'a>(s: &'a Host, query: &str) -> Vec<Group<'a>> {
    let mut out = Vec::new();
    let recent: Vec<&Model> = recent(s).into_iter().filter(|m| m.matches(query)).collect();
    if !recent.is_empty() {
        out.push(Group {
            id: None,
            name: words::recent_models().to_owned(),
            models: recent,
            error: None,
        });
    }
    for p in s.models.list.iter().flatten() {
        let models: Vec<&Model> = p.models.iter().filter(|m| m.matches(query)).collect();
        // A search leaves out the providers with nothing it found.
        if !query.is_empty() && models.is_empty() {
            continue;
        }
        out.push(Group {
            id: Some(&p.id),
            name: p.name.clone(),
            models,
            error: p.error.as_deref(),
        });
    }
    out
}

/// The lit group: the one picked when the search leaves it, else the first.
fn lit(s: &Host, groups: &[Group]) -> usize {
    groups
        .iter()
        .position(|g| g.id == s.models.group.as_deref())
        .unwrap_or(0)
}

/// Sets the composer's session to `value` and keeps it among the recent picks.
fn pick(s: &mut Host, value: String, tx: &mut Tx) {
    let Some((session, c)) = choices::current(s) else {
        return;
    };
    let session = session.to_owned();
    let unchanged = c.model.as_ref().is_some_and(|m| m.current == value);
    if !unchanged {
        if let Some(m) = choices::current_mut(s, &session).and_then(|c| c.model.as_mut()) {
            m.current = value.clone();
        }
        choices::set(s, &session, "model", &value);
    }
    let recent = &mut s.settings.prefs.recent_models;
    recent.retain(|v| *v != value);
    recent.insert(0, value);
    recent.truncate(RECENT);
    s.settings.save();
    close(s, tx);
}

fn group_row(p: &Pal, g: &Group, lit: bool, holds_current: bool) -> El {
    let id = g.id.map(str::to_owned);
    let key = format!("models-group-{}", g.id.unwrap_or("recent"));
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

fn model_row(p: &Pal, m: &Model, current: bool) -> El {
    let value = m.value.clone();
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
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| pick(s, value.clone(), tx));
    if current {
        item = item.fill(p.hover);
    }
    item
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
                        .and_then(|g| g.models.first())
                        .map(|m| m.value.clone());
                    if let Some(value) = first {
                        pick(s, value, tx);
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
            let holds = g.models.iter().any(|m| Some(&m.value) == now.as_ref());
            group_row(p, g, i == at, holds)
        }));
    let right = match (shown, &s.models.error) {
        (_, Some(e)) if s.models.list.is_none() => note(p, e),
        _ if s.models.loading => note(p, words::loading_models()),
        (None, _) => note(p, words::no_matching_model()),
        (Some(g), _) if g.models.is_empty() => {
            note(p, g.error.unwrap_or(words::no_matching_model()))
        }
        (Some(g), _) => col().w_full().gap(2.0).padding(6.0).children(
            g.models
                .iter()
                .map(|m| model_row(p, m, Some(&m.value) == now.as_ref())),
        ),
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
