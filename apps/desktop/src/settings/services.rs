//! Services: the MCP servers a chat in the open folder could use, where each is named, and the ones added here,
//! which codezal keeps in its `mcp.json`. A server's variables and headers are named, never shown. A server starts
//! with the sessions opened after it is added, so the one opened ahead for the home screen is opened again.
//!
//! Signing in to a server stays in the terminal (`codezal mcp login <name>`): codezal asks for it there.
//!
//! Above the form sits the catalog of known services (`catalog`), each added with one press.

use rune::{El, TextEdit, Tx, col, row, text, text_input};
use serde_json::{Map, Value, json};
use session_view::palette::Pal;

use super::calls::Call;
use super::catalog::{self, Filter};
use super::logos::{Logos, logo};
use super::view::{button, marked_line, note, section, style};
use super::words;
use crate::host::Host;

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub name: String,
    pub from: String,
    pub what: String,
    pub not_used: Option<String>,
    pub secrets: Vec<String>,
    pub signed_in: bool,
    /// Signed in to with an OAuth app of the person's own, which codezal keeps for it.
    pub own_app: bool,
    pub removable: bool,
}

#[derive(Default)]
pub struct State {
    pub list: Vec<Server>,
    pub loading: bool,
    pub error: Option<String>,
    /// The server whose Remove was pressed once; the second press removes it.
    pub removing: Option<String>,
    pub name: TextEdit,
    /// A program and its arguments, or an `http(s)://` address.
    pub target: TextEdit,
    /// `NAME=value` pairs, separated by commas: a program's variables, or an address's headers.
    pub values: TextEdit,
    pub sending: bool,
    pub note: Option<String>,
    /// What the catalog shows when nothing is searched for.
    pub filter: Filter,
    pub find: TextEdit,
    /// The catalog service being added, while its request runs.
    pub adding: Option<String>,
    /// The catalog service whose API key or OAuth app is being written, and the key or the app's secret.
    pub keying: Option<String>,
    pub key: TextEdit,
    /// The client id of the person's OAuth app being written.
    pub client_id: TextEdit,
    pub catalog_error: Option<String>,
    /// The catalog's logos, decoded the first time the page opens.
    pub logos: Option<Logos>,
}

pub fn servers(v: &Value) -> Vec<Server> {
    v["servers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some(Server {
                name: s["name"].as_str()?.to_owned(),
                from: s["from"].as_str().unwrap_or_default().to_owned(),
                what: s["what"].as_str().unwrap_or_default().to_owned(),
                not_used: s["notUsed"].as_str().map(str::to_owned),
                secrets: s["secrets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                signed_in: s["signedIn"].as_bool().unwrap_or(false),
                own_app: s["ownApp"].as_bool().unwrap_or(false),
                removable: s["removable"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

pub fn enter(s: &mut Host) {
    let st = &mut s.settings.services;
    st.loading = true;
    st.removing = None;
    // A key half written is not kept past leaving the page.
    st.keying = None;
    st.key = TextEdit::new("");
    st.client_id = TextEdit::new("");
    st.catalog_error = None;
    if st.logos.is_none()
        && let Some(waker) = s.waker.clone()
    {
        s.settings.services.logos = Some(Logos::load(waker));
    }
    let cwd = s.cwd.clone();
    super::call(s, Call::McpList { cwd });
}

pub fn listed(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.services;
    st.loading = false;
    match r {
        Ok(v) => {
            st.list = servers(&v);
            st.error = None;
        }
        // An older codezal does not know the request.
        Err(e) => st.error = Some(e),
    }
}

/// A server was added, removed or signed out of: the list is read again, and new sessions get the change.
pub fn changed(s: &mut Host, added: bool, r: Result<Value, String>) {
    let st = &mut s.settings.services;
    st.sending = false;
    let from_catalog = st.adding.take().is_some();
    match r {
        Ok(_) => {
            if from_catalog {
                st.keying = None;
                st.key = TextEdit::new("");
                st.client_id = TextEdit::new("");
                st.catalog_error = None;
            } else if added {
                st.name = TextEdit::new("");
                st.target = TextEdit::new("");
                st.values = TextEdit::new("");
                st.note = Some(words::server_added().to_owned());
            }
            st.error = None;
            s.choices.stale = true;
            enter(s);
        }
        Err(e) if from_catalog => st.catalog_error = Some(e),
        Err(e) => st.error = Some(e),
    }
}

/// The request that adds what the form holds, or why it cannot be sent.
pub fn request(name: &str, target: &str, values: &str) -> Result<Value, &'static str> {
    let name = name.trim();
    let target = target.trim();
    if name.is_empty() {
        return Err(words::server_needs_name());
    }
    if target.is_empty() {
        return Err(words::server_needs_target());
    }
    let mut pairs = Map::new();
    for item in values.split(',').map(str::trim).filter(|i| !i.is_empty()) {
        match item.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => {
                pairs.insert(k.trim().to_owned(), Value::String(v.trim().to_owned()));
            }
            _ => return Err(words::server_bad_values()),
        }
    }
    let mut v = serde_json::Map::new();
    v.insert("name".to_owned(), json!(name));
    if target.starts_with("http://") || target.starts_with("https://") {
        v.insert("url".to_owned(), json!(target));
        if !pairs.is_empty() {
            v.insert("headers".to_owned(), Value::Object(pairs));
        }
    } else {
        v.insert(
            "command".to_owned(),
            json!(target.split_whitespace().collect::<Vec<_>>()),
        );
        if !pairs.is_empty() {
            v.insert("env".to_owned(), Value::Object(pairs));
        }
    }
    Ok(Value::Object(v))
}

fn add(s: &mut Host, tx: &mut Tx) {
    let st = &mut s.settings.services;
    if st.sending {
        return;
    }
    match request(&st.name.text, &st.target.text, &st.values.text) {
        Ok(params) => {
            st.sending = true;
            st.error = None;
            st.note = None;
            super::call(s, Call::McpAdd { params });
        }
        Err(why) => st.error = Some(why.to_owned()),
    }
    tx.instant();
}

fn server_row(s: &Host, p: &Pal, sv: &Server) -> El {
    let st = &s.settings.services;
    let mut about = vec![sv.what.clone(), words::named_in(&sv.from)];
    if !sv.secrets.is_empty() {
        about.push(words::sets_values(&sv.secrets.join(", ")));
    }
    if sv.signed_in {
        about.push(words::signed_in().to_owned());
    }
    if let Some(why) = &sv.not_used {
        about.push(words::not_used(why));
    }
    let name = sv.name.clone();
    let control = if sv.removable {
        let confirming = st.removing.as_deref() == Some(&sv.name);
        let label = if confirming {
            words::server_remove_confirm()
        } else {
            words::remove()
        };
        button(p, &format!("server-remove-{name}"), label).on_press_tx(
            move |s: &mut Host, tx: &mut Tx| {
                let st = &mut s.settings.services;
                if st.removing.as_deref() == Some(&name) {
                    st.removing = None;
                    super::call(s, Call::McpRemove { name: name.clone() });
                } else {
                    st.removing = Some(name.clone());
                }
                tx.instant();
            },
        )
    } else if sv.signed_in {
        button(p, &format!("server-logout-{name}"), words::sign_out()).on_press_tx(
            move |s: &mut Host, tx: &mut Tx| {
                super::call(s, Call::McpLogout { name: name.clone() });
                tx.instant();
            },
        )
    } else {
        rune::el()
    };
    let known = catalog::of(&sv.what);
    let mark = logo(
        p,
        st.logos.as_ref(),
        known.map(|e| e.id.as_str()),
        known.map_or(&sv.name, |e| &e.name),
        32.0,
    );
    marked_line(
        p,
        &format!("server-{}", sv.name),
        Some(mark),
        &sv.name,
        Some(&about.join(" · ")),
        control,
    )
}

fn field(
    p: &Pal,
    key: &'static str,
    label: &str,
    edit: &TextEdit,
    hint: &str,
    get: fn(&mut Host) -> &mut TextEdit,
) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(
            text(label.to_owned())
                .font(style(13.0, 500.0))
                .color(p.text),
        )
        // The box holds the line in its middle; a bare input sets its text at the top.
        .child(
            row()
                .w_full()
                .h(30.0)
                .px(11.0)
                .radius(9.0)
                .center_y()
                .fill(p.bg_base)
                .border(1.0, p.border)
                .child(
                    text_input(edit, style(13.0, 400.0))
                        .key(key)
                        .single_line()
                        .label(label.to_owned())
                        .placeholder(hint.to_owned(), p.faint)
                        .color(p.text)
                        .on_edit(get)
                        .on_submit(add)
                        .grow(1.0)
                        .min_w(0.0),
                ),
        )
}

fn form(s: &Host, p: &Pal) -> El {
    let st = &s.settings.services;
    let send = if st.sending {
        super::view::value(p, words::adding())
    } else {
        button(p, "server-add", words::add()).on_press_tx(add)
    };
    col()
        .key("server-form")
        .w_full()
        .px(18.0)
        .py(14.0)
        .gap(12.0)
        .child(field(
            p,
            "server-name",
            words::server_name(),
            &st.name,
            "docs",
            |s| &mut s.settings.services.name,
        ))
        .child(field(
            p,
            "server-target",
            words::server_target(),
            &st.target,
            words::server_target_hint(),
            |s| &mut s.settings.services.target,
        ))
        .child(field(
            p,
            "server-values",
            words::server_values(),
            &st.values,
            words::server_values_hint(),
            |s| &mut s.settings.services.values,
        ))
        .child(row().w_full().child(rune::el().grow(1.0)).child(send))
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let st = &s.settings.services;
    let mut out = Vec::new();
    if st.list.is_empty() {
        let empty = if st.loading {
            words::loading()
        } else {
            words::no_servers()
        };
        out.push(note(p, empty));
    } else {
        let rows = st.list.iter().map(|sv| server_row(s, p, sv)).collect();
        out.push(section(p, "servers", words::servers(), rows));
    }
    out.push(catalog::view(s, p));
    out.push(section(
        p,
        "add-server",
        words::add_server(),
        vec![form(s, p)],
    ));
    if let Some(n) = &st.note {
        out.push(note(p, n.clone()));
    }
    if let Some(e) = &st.error {
        out.push(text(e.clone()).font(style(13.0, 400.0)).color(p.danger));
    }
    out.push(note(p, words::servers_about()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_are_read_with_what_they_set_but_no_values() {
        let v = json!({"servers": [
            {"name": "docs", "from": "mcp.json", "what": "https://x/mcp", "notUsed": null,
             "secrets": ["X-Key"], "signedIn": true, "removable": true},
            {"from": "config.json"}
        ]});
        let list = servers(&v);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].secrets, ["X-Key"]);
        assert!(list[0].signed_in && list[0].removable);
    }

    #[test]
    fn the_form_reads_a_program_or_an_address_with_its_values() {
        let v = request("fs", "npx -y srv /tmp", "TOKEN=abc, MODE = ro").unwrap();
        assert_eq!(v["command"], json!(["npx", "-y", "srv", "/tmp"]));
        assert_eq!(v["env"]["MODE"], "ro");
        let v = request("docs", "https://x/mcp", "Authorization=Bearer t").unwrap();
        assert_eq!(v["url"], "https://x/mcp");
        assert_eq!(v["headers"]["Authorization"], "Bearer t");
        assert!(v.get("env").is_none());
        assert!(request("", "npx", "").is_err());
        assert!(request("x", " ", "").is_err());
        assert!(request("x", "npx", "novalue").is_err());
    }
}
