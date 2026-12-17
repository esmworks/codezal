//! The settings picked for codezal itself rather than for the window: automatic titles, the mode new chats start
//! in, the advisor's model, the context limit and a SearXNG instance. Codezal keeps them beside its config file, which wins where it
//! names one; such a row shows the value and says where to change it.

pub mod words;

use rune::{El, PopupAnchor, PopupItem, PopupMenu, TextEdit, Tx, row, text_input};
use serde_json::{Value, json};
use session_view::palette::Pal;

use super::calls::Call;
use super::view::{button, choice, line, section, style, toggle, value};
use crate::host::Host;

const AUTO_TITLE: &str = "autoTitle";
const DEFAULT_MODE: &str = "defaultMode";
const ADVISOR: &str = "advisorModel";
const SEARXNG: &str = "searxngUrl";
const CONTEXT_LIMIT: &str = "contextLimit";
/// The limits offered besides the model's own window, in tokens.
const LIMITS: [u64; 4] = [100_000, 200_000, 400_000, 1_000_000];

#[derive(Default)]
pub struct State {
    /// What codezal last said of the settings; none until it answers.
    pub values: Option<Value>,
    pub loading: bool,
    pub error: Option<String>,
    /// The SearXNG address being typed; none when the field is closed.
    pub url: Option<TextEdit>,
}

pub fn enter(s: &mut Host) {
    let st = &mut s.settings.picked;
    if st.loading {
        return;
    }
    st.loading = true;
    super::call(s, Call::Settings);
}

fn set(s: &mut Host, key: &str, value: Value, tx: &mut Tx) {
    s.settings.picked.loading = true;
    super::call(
        s,
        Call::SettingsSet {
            key: key.to_owned(),
            value,
        },
    );
    tx.instant();
}

/// Codezal's answer to a read or a pick: the settings as they now stand, or why not.
pub fn taken(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.picked;
    st.loading = false;
    match r {
        Ok(v) => {
            st.values = Some(v);
            st.error = None;
            st.url = None;
        }
        Err(e) => st.error = Some(e),
    }
}

/// One setting of codezal's answer: its value and whether `config.json` fixes it.
fn setting<'a>(values: Option<&'a Value>, key: &str) -> Option<(&'a Value, bool)> {
    let v = values?.get(key)?;
    Some((v.get("value")?, v["fixed"].as_bool().unwrap_or(false)))
}

/// Another part of a setting than its value, such as the modes `defaultMode` offers.
fn field<'a>(s: &'a Host, key: &str, part: &str) -> Option<&'a Value> {
    s.settings.picked.values.as_ref()?.get(key)?.get(part)
}

fn get<'a>(s: &'a Host, key: &str) -> Option<(&'a Value, bool)> {
    setting(s.settings.picked.values.as_ref(), key)
}

/// The about text, with where to change it when `config.json` fixes the setting.
fn about(text: &str, fixed: bool) -> String {
    if fixed {
        words::fixed(text)
    } else {
        text.to_owned()
    }
}

fn placeholder(p: &Pal, s: &Host) -> El {
    value(
        p,
        if s.settings.picked.loading {
            super::words::loading()
        } else {
            "—"
        },
    )
}

pub fn auto_title(s: &Host, p: &Pal) -> El {
    let Some((v, fixed)) = get(s, AUTO_TITLE) else {
        return line(
            p,
            "auto-title",
            words::auto_title(),
            Some(words::auto_title_about()),
            placeholder(p, s),
        );
    };
    let on = v.as_bool().unwrap_or(true);
    line(
        p,
        "auto-title",
        words::auto_title(),
        Some(&about(words::auto_title_about(), fixed)),
        toggle(
            p,
            "auto-title",
            on,
            !fixed,
            move |s: &mut Host, tx: &mut Tx| set(s, AUTO_TITLE, json!(!on), tx),
        ),
    )
}

/// A menu of `options` (value, name) under the row's button, picking for `key`.
fn menu(
    key: &'static str,
    anchor: &str,
    current: &Value,
    options: Vec<(Value, String)>,
    tx: &mut Tx,
) {
    let mut m = PopupMenu::new();
    for (i, (v, name)) in options.iter().enumerate() {
        m = m.item(PopupItem::new(i.to_string(), name.clone()).checked(v == current));
    }
    tx.popup_menu(
        m,
        PopupAnchor::Key(anchor.to_owned()),
        move |s: &mut Host, picked, tx: &mut Tx| {
            let chosen = picked
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| options.get(i));
            if let Some((v, _)) = chosen {
                set(s, key, v.clone(), tx);
            }
        },
    );
}

pub fn default_mode(s: &Host, p: &Pal) -> El {
    let Some((v, fixed)) = get(s, DEFAULT_MODE) else {
        return line(
            p,
            "default-mode",
            words::default_mode(),
            Some(words::default_mode_about()),
            placeholder(p, s),
        );
    };
    let current = v.as_str().unwrap_or_default().to_owned();
    let name = crate::words::mode_name(&current);
    let control = if fixed {
        value(p, name)
    } else {
        let modes: Vec<(Value, String)> = field(s, DEFAULT_MODE, "modes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|m| (json!(m), crate::words::mode_name(m)))
            .collect();
        choice(p, "choose-default-mode", &name).on_press_tx(move |_s: &mut Host, tx: &mut Tx| {
            menu(
                DEFAULT_MODE,
                "choose-default-mode",
                &json!(current),
                modes.clone(),
                tx,
            );
        })
    };
    line(
        p,
        "default-mode",
        words::default_mode(),
        Some(&about(words::default_mode_about(), fixed)),
        control,
    )
}

/// The advisor's model, picked among the models new chats can use, which the model page has read.
pub fn advisor(s: &Host, p: &Pal) -> El {
    let Some((v, fixed)) = get(s, ADVISOR) else {
        return line(
            p,
            "advisor",
            words::advisor(),
            Some(words::advisor_about()),
            placeholder(p, s),
        );
    };
    let models: Vec<(String, String)> = s
        .settings
        .model
        .model
        .as_ref()
        .map(|c| c.options.clone())
        .unwrap_or_default();
    let current = v.clone();
    let name = match v.as_str() {
        None => words::off().to_owned(),
        Some(m) => models
            .iter()
            .find(|(id, _)| id == m)
            .map_or_else(|| m.to_owned(), |(_, n)| n.clone()),
    };
    let control = if fixed {
        value(p, name)
    } else {
        let mut options = vec![(Value::Null, words::off().to_owned())];
        options.extend(models.into_iter().map(|(id, n)| (Value::String(id), n)));
        choice(p, "choose-advisor", &name).on_press_tx(move |_s: &mut Host, tx: &mut Tx| {
            menu(ADVISOR, "choose-advisor", &current, options.clone(), tx);
        })
    };
    line(
        p,
        "advisor",
        words::advisor(),
        Some(&about(words::advisor_about(), fixed)),
        control,
    )
}

/// A number of tokens as the row shows it: `200K`, `1M`, or `150.5K` for one picked elsewhere.
fn tokens(n: u64) -> String {
    if n >= 1_000_000 && n.is_multiple_of(1_000_000) {
        format!("{}M", n / 1_000_000)
    } else if n.is_multiple_of(1_000) {
        format!("{}K", n / 1_000)
    } else {
        format!("{:.1}K", n as f64 / 1_000.0)
    }
}

/// The most context a conversation builds up before it is compacted: the model's window, or less, which makes
/// each call cheaper, as every call pays for the whole context.
pub fn context_limit(s: &Host, p: &Pal) -> El {
    let Some((v, fixed)) = get(s, CONTEXT_LIMIT) else {
        return line(
            p,
            "context-limit",
            words::context_limit(),
            Some(words::context_limit_about()),
            placeholder(p, s),
        );
    };
    let current = v.clone();
    let name = v
        .as_u64()
        .map_or_else(|| words::model_window().to_owned(), tokens);
    let control = if fixed {
        value(p, name)
    } else {
        let mut options = vec![(Value::Null, words::model_window().to_owned())];
        let mut limits = LIMITS.to_vec();
        // One picked elsewhere, as in the terminal, stays among the choices.
        if let Some(n) = v.as_u64().filter(|n| !limits.contains(n)) {
            limits.push(n);
            limits.sort_unstable();
        }
        options.extend(limits.into_iter().map(|n| (json!(n), tokens(n))));
        choice(p, "choose-context-limit", &name).on_press_tx(move |_s: &mut Host, tx: &mut Tx| {
            menu(
                CONTEXT_LIMIT,
                "choose-context-limit",
                &current,
                options.clone(),
                tx,
            );
        })
    };
    line(
        p,
        "context-limit",
        words::context_limit(),
        Some(&about(words::context_limit_about(), fixed)),
        control,
    )
}

fn send_url(s: &mut Host, tx: &mut Tx) {
    let Some(field) = s.settings.picked.url.take() else {
        return;
    };
    let url = field.text.trim().to_owned();
    set(
        s,
        SEARXNG,
        if url.is_empty() {
            Value::Null
        } else {
            json!(url)
        },
        tx,
    );
}

fn url_field(p: &Pal, field: &TextEdit) -> El {
    row()
        .w_full()
        .px(18.0)
        .pb(14.0)
        .gap(8.0)
        .center_y()
        .child(
            text_input(field, style(13.0, 400.0))
                .key("searxng-url")
                .single_line()
                .label(words::searxng())
                .placeholder(words::searxng_placeholder(), p.faint)
                .color(p.text)
                .on_edit(|s: &mut Host| {
                    s.settings
                        .picked
                        .url
                        .get_or_insert_with(|| TextEdit::new(""))
                })
                .on_submit(send_url)
                .on_escape(|s: &mut Host, tx: &mut Tx| {
                    s.settings.picked.url = None;
                    tx.instant();
                })
                .grow(1.0)
                .min_w(0.0)
                .h(30.0)
                .px(11.0)
                .radius(9.0)
                .fill(p.bg_base)
                .border(1.0, p.border),
        )
        .child(
            button(p, "searxng-cancel", super::words::cancel()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.settings.picked.url = None;
                    tx.instant();
                },
            ),
        )
        .child(button(p, "searxng-save", super::words::save()).on_press_tx(send_url))
}

/// The web search section: a SearXNG instance in place of the provider's own search.
pub fn search(s: &Host, p: &Pal) -> El {
    let st = &s.settings.picked;
    let head = match get(s, SEARXNG) {
        None => line(
            p,
            "searxng",
            words::searxng(),
            Some(words::searxng_about()),
            placeholder(p, s),
        ),
        Some((v, fixed)) => {
            let url = v.as_str().map(str::to_owned);
            let control = if fixed {
                let engine = field(s, SEARXNG, "engine").and_then(Value::as_str);
                value(
                    p,
                    url.clone()
                        .unwrap_or_else(|| words::engine_in_file(engine.unwrap_or_default())),
                )
            } else if st.url.is_some() {
                rune::el()
            } else {
                let start = url.clone().unwrap_or_default();
                let mut buttons = row().gap(8.0);
                if url.is_some() {
                    buttons =
                        buttons.child(button(p, "searxng-clear", words::clear()).on_press_tx(
                            |s: &mut Host, tx: &mut Tx| set(s, SEARXNG, Value::Null, tx),
                        ));
                }
                buttons.child(button(p, "searxng-edit", words::edit()).on_press_tx(
                    move |s: &mut Host, tx: &mut Tx| {
                        s.settings.picked.url = Some(TextEdit::new(&start));
                        tx.focus("searxng-url", false);
                        tx.instant();
                    },
                ))
            };
            let shown = match (&url, fixed) {
                (Some(u), false) => format!("{u} · {}", words::searxng_about()),
                _ => about(words::searxng_about(), fixed),
            };
            line(p, "searxng", words::searxng(), Some(&shown), control)
        }
    };
    let mut rows = vec![head];
    if let Some(field) = &st.url {
        rows.push(url_field(p, field));
    }
    section(p, "search", words::search(), rows)
}

/// What codezal said went wrong with the last read or pick.
pub fn error(s: &Host, p: &Pal) -> Option<El> {
    let e = s.settings.picked.error.clone()?;
    Some(rune::text(e).font(style(13.0, 400.0)).color(p.danger))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn a_setting_reads_as_its_value_and_whether_the_config_file_fixes_it() {
        let v = json!({"autoTitle": {"value": false, "fixed": true}, "advisorModel": {"value": null},
                       "defaultMode": {"fixed": false}});
        let get = |key: &str| super::setting(Some(&v), key).map(|(v, f)| (v.clone(), f));
        assert_eq!(get("autoTitle"), Some((json!(false), true)));
        assert_eq!(get("advisorModel"), Some((json!(null), false)));
        // A setting codezal gave no value for, or did not name, shows as not read yet.
        assert_eq!(get("defaultMode"), None);
        assert_eq!(get("searxngUrl"), None);
        assert_eq!(super::setting(None, "autoTitle"), None);
        assert_eq!(super::about("x", false), "x");
        assert_ne!(super::about("x", true), "x");
    }

    #[test]
    fn a_limit_reads_in_thousands_or_millions_of_tokens() {
        assert_eq!(super::tokens(200_000), "200K");
        assert_eq!(super::tokens(1_000_000), "1M");
        assert_eq!(super::tokens(1_500_000), "1500K");
        assert_eq!(super::tokens(150_500), "150.5K");
    }
}
