//! Connection › Other provider: a provider at an address of the person's, OpenAI or Anthropic compatible. Its kind
//! of API, its address, its name and its key are filled in together; codezal then asks it for its models and keeps
//! it only when it answers, with its key in the same file as any other typed key. One added so is removed again from
//! its row, with its key, by two presses.

use rune::{El, TextEdit, Tx, col, row, text, text_input};
use serde_json::{Value, json};
use session_view::palette::Pal;

use super::calls::Call;
use super::connection::Provider;
use super::view::{button, line, section, style};
use super::words;
use crate::host::Host;

/// The kind of API it speaks, as codezal names it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Api {
    #[default]
    OpenAi,
    Anthropic,
}

impl Api {
    fn id(self) -> &'static str {
        match self {
            Api::OpenAi => "openai",
            Api::Anthropic => "anthropic",
        }
    }
}

/// What is typed for the provider to add. The key leaves the field as it is sent.
#[derive(Default)]
pub struct Form {
    pub open: bool,
    pub api: Api,
    pub address: TextEdit,
    pub name: TextEdit,
    pub key: TextEdit,
    /// It was sent and codezal has not answered.
    pub sending: bool,
    /// Why it was not added, or what is being done.
    pub note: Option<String>,
}

/// The host of an address, the name a provider gets when none is typed: without a user and password before it,
/// its port after it, or the brackets of an IPv6 one.
pub fn host(address: &str) -> String {
    let rest = address.split_once("://").map_or("", |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let at = authority.rsplit('@').next().unwrap_or_default();
    match at.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default().to_owned(),
        None => at.split(':').next().unwrap_or_default().to_owned(),
    }
}

/// What `_codezal/providers/add` is sent for what was typed, or why it cannot be sent.
pub fn params(api: Api, address: &str, name: &str, key: &str) -> Result<Value, &'static str> {
    let address = address.trim().trim_end_matches('/');
    if !(address.starts_with("https://") || address.starts_with("http://")) {
        return Err(words::address_scheme());
    }
    let name = match name.trim() {
        "" => host(address),
        n => n.to_owned(),
    };
    if name.is_empty() {
        return Err(words::address_scheme());
    }
    let mut params = serde_json::Map::new();
    params.insert("name".to_owned(), json!(name));
    params.insert("apiType".to_owned(), json!(api.id()));
    params.insert("baseUrl".to_owned(), json!(address));
    let key = key.trim();
    if !key.is_empty() {
        params.insert("apiKey".to_owned(), json!(key));
    }
    Ok(Value::Object(params))
}

fn open(s: &mut Host, tx: &mut Tx) {
    s.settings.connection.other = Form {
        open: true,
        ..Form::default()
    };
    tx.focus("other-address", false);
    tx.instant();
}

fn close(s: &mut Host, tx: &mut Tx) {
    // A request on its way still counts when it comes back; only the form goes.
    s.settings.connection.other = Form::default();
    tx.instant();
}

fn submit(s: &mut Host, tx: &mut Tx) {
    let f = &mut s.settings.connection.other;
    if f.sending {
        return;
    }
    let made = params(f.api, &f.address.text, &f.name.text, &f.key.text);
    let params = match made {
        Ok(p) => p,
        Err(why) => {
            f.note = Some(why.to_owned());
            tx.focus("other-address", false);
            tx.instant();
            return;
        }
    };
    // The field lets go of the key at once; codezal has the only copy from here.
    f.key = TextEdit::new("");
    f.sending = true;
    f.note = Some(words::asking_models(
        params
            .get("baseUrl")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    ));
    s.settings.connection.notice = None;
    super::call(s, Call::Add { params });
    tx.instant();
}

/// Codezal added the provider, or said why not.
pub fn added(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.connection;
    match r {
        Ok(v) => {
            st.other = Form::default();
            st.error = None;
            let name = v.get("name").and_then(Value::as_str).unwrap_or_default();
            st.notice = Some(match v.get("warning").and_then(Value::as_str) {
                Some(w) => format!("{name}: {w}"),
                None => words::added(name),
            });
            super::connection::providers_changed(s);
        }
        Err(e) => {
            if st.other.open {
                st.other.sending = false;
                st.other.note = Some(e);
            } else {
                st.error = Some(e);
            }
        }
    }
}

/// The provider a model id such as `lab::model` belongs to.
fn provider_of(model: &str) -> Option<&str> {
    model.split_once("::").map(|(p, _)| p)
}

/// Whether a chat or new chats use one of provider `id`'s models: it cannot go while they do.
fn in_use(s: &Host, id: &str) -> bool {
    let open = s.choices.open.as_ref().map(|(_, c)| c);
    let current = crate::choices::current(s).map(|(_, c)| c);
    open.into_iter()
        .chain(current)
        .filter_map(|c| c.model.as_ref())
        .chain(s.settings.model.model.as_ref())
        .any(|m| provider_of(&m.current) == Some(id))
}

fn remove(s: &mut Host, id: &str, name: &str, tx: &mut Tx) {
    let st = &mut s.settings.connection;
    if st.removing.as_deref() != Some(id) {
        st.removing = Some(id.to_owned());
        st.error = None;
        tx.instant();
        return;
    }
    st.removing = None;
    if in_use(s, id) {
        s.settings.connection.error = Some(words::remove_in_use(name));
        tx.instant();
        return;
    }
    s.settings.connection.notice = None;
    super::call(
        s,
        Call::Remove {
            provider: id.to_owned(),
            name: name.to_owned(),
        },
    );
    tx.instant();
}

/// The control of an added provider's row: Remove, then, once pressed, a second press to confirm it.
pub fn remove_control(s: &Host, p: &Pal, pr: &Provider) -> El {
    let (id, name) = (pr.id.clone(), pr.name.clone());
    let asked = s.settings.connection.removing.as_deref() == Some(pr.id.as_str());
    let press = button(
        p,
        &format!("remove-{}", pr.id),
        if asked {
            words::remove_confirm()
        } else {
            words::remove()
        },
    )
    .on_press_tx(move |s: &mut Host, tx: &mut Tx| remove(s, &id, &name, tx));
    if !asked {
        return press;
    }
    row()
        .gap(8.0)
        .child(
            button(p, &format!("remove-cancel-{}", pr.id), words::cancel()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.settings.connection.removing = None;
                    tx.instant();
                },
            ),
        )
        .child(press)
}

/// Codezal removed the provider, or said why not.
pub fn removed(s: &mut Host, name: String, r: Result<Value, String>) {
    let st = &mut s.settings.connection;
    match r {
        Ok(_) => {
            st.error = None;
            st.notice = Some(words::removed(&name));
        }
        Err(e) => st.error = Some(e),
    }
    // Even a removal that failed half way may have changed what can be called.
    super::connection::providers_changed(s);
}

fn api_button(p: &Pal, api: Api, current: Api) -> El {
    let label = match api {
        Api::OpenAi => words::openai_compatible(),
        Api::Anthropic => words::anthropic_compatible(),
    };
    let on = api == current;
    let mut b = row()
        .key(format!("other-api-{}", api.id()))
        .h(30.0)
        .px(13.0)
        .radius(9.0)
        .center()
        .border(1.0, if on { p.text } else { p.border })
        .fill(if on { p.layer2 } else { p.bg_base })
        .child(
            text(label.to_owned())
                .font(style(13.0, if on { 500.0 } else { 400.0 }))
                .color(p.text),
        );
    if !on {
        b = b
            .hover(p.hover)
            .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                s.settings.connection.other.api = api;
                tx.instant();
            });
    }
    b
}

/// A labelled text field of the form.
fn field(
    p: &Pal,
    key: &'static str,
    label: &str,
    edit: &TextEdit,
    placeholder: &str,
    secure: bool,
    get: fn(&mut Host) -> &mut TextEdit,
) -> El {
    let mut input = text_input(edit, style(13.0, 400.0))
        .key(key)
        .single_line()
        .label(label.to_owned())
        .placeholder(placeholder.to_owned(), p.faint)
        .color(p.text)
        .on_edit(get)
        .on_submit(submit)
        .on_escape(close)
        .grow(1.0)
        .min_w(0.0);
    if secure {
        input = input.secure();
    }
    // The box holds the line in its middle; a bare input sets its text at the top.
    let boxed = row()
        .grow(1.0)
        .min_w(0.0)
        .h(30.0)
        .px(11.0)
        .radius(9.0)
        .center_y()
        .fill(p.bg_base)
        .border(1.0, p.border)
        .child(input);
    row()
        .w_full()
        .px(18.0)
        .py(7.0)
        .gap(14.0)
        .center_y()
        .child(
            text(label.to_owned())
                .font(style(13.0, 500.0))
                .color(p.text)
                .w(110.0),
        )
        .child(boxed)
}

fn form(f: &Form, p: &Pal) -> El {
    let example = match f.api {
        Api::OpenAi => "http://localhost:11434/v1",
        Api::Anthropic => "https://gateway.example.com",
    };
    let host_name = host(f.address.text.trim());
    let name_hint = if host_name.is_empty() {
        words::other_name_hint().to_owned()
    } else {
        host_name
    };
    let kinds = row()
        .w_full()
        .px(18.0)
        .pt(14.0)
        .pb(7.0)
        .gap(14.0)
        .center_y()
        .child(
            text(words::api_kind().to_owned())
                .font(style(13.0, 500.0))
                .color(p.text)
                .w(110.0),
        )
        .child(api_button(p, Api::OpenAi, f.api))
        .child(api_button(p, Api::Anthropic, f.api));
    let mut foot = row().w_full().px(18.0).pt(7.0).pb(14.0).gap(8.0).center_y();
    let note = f
        .note
        .clone()
        .unwrap_or_else(|| words::other_about_check().to_owned());
    foot = foot.child(
        text(note)
            .font(style(12.5, 400.0).lh(18.0))
            .color(if f.sending || f.note.is_none() {
                p.faint
            } else {
                p.danger
            })
            .wrap()
            .grow(1.0)
            .min_w(0.0),
    );
    if !f.sending {
        foot = foot
            .child(button(p, "other-cancel", words::cancel()).on_press_tx(close))
            .child(button(p, "other-add", words::add()).on_press_tx(submit));
    }
    col()
        .w_full()
        .child(kinds)
        .child(field(
            p,
            "other-address",
            words::address(),
            &f.address,
            example,
            false,
            |s| &mut s.settings.connection.other.address,
        ))
        .child(field(
            p,
            "other-name",
            words::name(),
            &f.name,
            &name_hint,
            false,
            |s| &mut s.settings.connection.other.name,
        ))
        .child(field(
            p,
            "other-key",
            words::api_key(),
            &f.key,
            words::other_key_hint(),
            true,
            |s| &mut s.settings.connection.other.key,
        ))
        .child(foot)
}

/// The section under the providers: a row that opens the form, or the form.
pub fn view(s: &Host, p: &Pal) -> El {
    let f = &s.settings.connection.other;
    let body = if f.open {
        form(f, p)
    } else {
        line(
            p,
            "other",
            words::other_address(),
            Some(words::other_about()),
            button(p, "other-open", words::add()).on_press_tx(open),
        )
    };
    section(p, "other", words::other_provider(), vec![body])
}

#[cfg(test)]
mod tests {
    use super::{Api, host, in_use, params, provider_of};
    use crate::choices::Choices;
    use crate::settings::model::Choice;
    use serde_json::json;

    #[test]
    fn what_is_typed_becomes_what_codezal_is_sent() {
        assert_eq!(
            params(Api::OpenAi, " http://localhost:11434/v1/ ", "", "").unwrap(),
            json!({"name": "localhost", "apiType": "openai", "baseUrl": "http://localhost:11434/v1"})
        );
        assert_eq!(
            params(Api::Anthropic, "https://gw.example.com", " Lab ", " sk-1 ").unwrap(),
            json!({"name": "Lab", "apiType": "anthropic", "baseUrl": "https://gw.example.com", "apiKey": "sk-1"})
        );
        assert!(params(Api::OpenAi, "localhost:11434", "x", "").is_err());
        assert!(params(Api::OpenAi, "https://", "", "").is_err());
        assert_eq!(host("http://127.0.0.1:8080/v1"), "127.0.0.1");
        assert_eq!(host("http://[::1]:11434/v1"), "::1");
        assert_eq!(host("https://user:pw@gw.example.com/v1"), "gw.example.com");
        assert_eq!(host("https://gw.example.com?x=1"), "gw.example.com");
    }

    #[test]
    fn a_model_id_names_its_provider_before_the_double_colon() {
        assert_eq!(provider_of("my-lab::lab-model"), Some("my-lab"));
        assert_eq!(provider_of("org/model"), None);
    }

    #[test]
    fn a_provider_whose_model_the_open_chat_uses_is_in_use() {
        let mut s = crate::host::Host::for_test("/nowhere");
        assert!(!in_use(&s, "my-lab"));
        let model = Choice {
            id: "model".into(),
            current: "my-lab::lab-model".into(),
            options: Vec::new(),
        };
        s.choices.open = Some((
            "chat".into(),
            Choices {
                model: Some(model),
                ..Choices::default()
            },
        ));
        assert!(in_use(&s, "my-lab"));
        assert!(!in_use(&s, "my"));
    }
}
