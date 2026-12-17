//! Model: the model and thinking level new chats get. codezal keeps the last pick for new sessions, so a pick
//! here is made in a session opened for it and closed again, and open chats keep what they run with.

use rune::{El, PopupAnchor, PopupItem, PopupMenu, Tx};
use serde_json::Value;
use session_view::palette::Pal;

use super::calls::Call;
use super::view::{choice, line, note, section, style};
use super::words;
use crate::host::Host;

/// One of codezal's options for a session: its id, the value it has, and the values it takes with their names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub id: String,
    pub current: String,
    pub options: Vec<(String, String)>,
}

impl Choice {
    fn current_name(&self) -> String {
        self.options
            .iter()
            .find(|(v, _)| *v == self.current)
            .map_or_else(|| self.current.clone(), |(_, n)| n.clone())
    }
}

#[derive(Default)]
pub struct State {
    pub model: Option<Choice>,
    pub thinking: Option<Choice>,
    pub loading: bool,
    pub error: Option<String>,
}

/// Reads the `configOptions` codezal gives for a session.
pub fn choices(options: &Value) -> Vec<Choice> {
    options
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            Some(Choice {
                id: o["id"].as_str()?.to_owned(),
                current: o["currentValue"].as_str().unwrap_or_default().to_owned(),
                options: o["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| {
                        let value = v["value"].as_str()?.to_owned();
                        let name = v["name"].as_str().unwrap_or(&value).to_owned();
                        Some((value, name))
                    })
                    .collect(),
            })
        })
        .collect()
}

pub fn enter(s: &mut Host) {
    let st = &mut s.settings.model;
    if st.loading {
        return;
    }
    st.loading = true;
    let cwd = s.cwd.clone();
    super::call(s, Call::Defaults { cwd, set: None });
}

fn set(s: &mut Host, id: String, value: String) {
    s.settings.model.loading = true;
    s.choices.stale = true;
    let cwd = s.cwd.clone();
    super::call(
        s,
        Call::Defaults {
            cwd,
            set: Some((id, value)),
        },
    );
}

pub fn read(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.model;
    st.loading = false;
    match r {
        Ok(options) => {
            let all = choices(&options);
            st.model = all.iter().find(|c| c.id == "model").cloned();
            st.thinking = all.iter().find(|c| c.id == "thinking").cloned();
            st.error = None;
        }
        Err(e) => st.error = Some(e),
    }
}

fn pick(s: &mut Host, which: &'static str, tx: &mut Tx) {
    let st = &s.settings.model;
    let Some(c) = (if which == "model" {
        &st.model
    } else {
        &st.thinking
    }) else {
        return;
    };
    let mut menu = PopupMenu::new();
    for (value, name) in &c.options {
        menu = menu.item(PopupItem::new(value.clone(), name.clone()).checked(*value == c.current));
    }
    let id = c.id.clone();
    tx.popup_menu(
        menu,
        PopupAnchor::Key(format!("choose-{which}")),
        move |s: &mut Host, picked, tx: &mut Tx| {
            if let Some(v) = picked {
                set(s, id.clone(), v.to_owned());
                tx.instant();
            }
        },
    );
}

fn control(p: &Pal, which: &'static str, c: Option<&Choice>, loading: bool) -> El {
    match c {
        Some(c) if !c.options.is_empty() => {
            let label = if loading {
                words::loading().to_owned()
            } else {
                c.current_name()
            };
            choice(p, &format!("choose-{which}"), &label)
                .on_press_tx(move |s: &mut Host, tx: &mut Tx| pick(s, which, tx))
        }
        _ => super::view::value(p, if loading { words::loading() } else { "—" }),
    }
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let st = &s.settings.model;
    let rows = vec![
        line(
            p,
            "model",
            words::model(),
            Some(words::model_about()),
            control(p, "model", st.model.as_ref(), st.loading),
        ),
        line(
            p,
            "thinking",
            words::thinking(),
            Some(words::thinking_about()),
            control(p, "thinking", st.thinking.as_ref(), st.loading),
        ),
        super::picked::default_mode(s, p),
        super::picked::advisor(s, p),
        super::picked::context_limit(s, p),
    ];
    let mut out = vec![section(p, "defaults", words::defaults(), rows)];
    let empty = st.model.as_ref().is_some_and(|m| m.options.is_empty());
    if empty && !st.loading {
        out.push(note(p, words::no_models()));
    }
    if let Some(e) = &st.error {
        out.push(
            rune::text(e.clone())
                .font(style(13.0, 400.0))
                .color(p.danger),
        );
    }
    out.extend(super::picked::error(s, p));
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn the_options_codezal_gives_are_read_with_their_names() {
        let v = json!([
            {"id": "model", "currentValue": "anthropic::opus", "options": [
                {"value": "anthropic::opus", "name": "opus"},
                {"value": "anthropic::sonnet"}
            ]},
            {"id": "thinking", "currentValue": "default", "options": []},
            {"name": "no id"}
        ]);
        let c = super::choices(&v);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].current_name(), "opus");
        assert_eq!(c[0].options[1].1, "anthropic::sonnet");
        assert_eq!(c[1].current_name(), "default");
    }
}
