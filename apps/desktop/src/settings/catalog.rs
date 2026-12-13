//! The catalog of services that run an MCP server on the web, each a press away from codezal's `mcp.json`. It holds
//! only the servers meant to work with codezal as they are: those that ask nothing, those whose sign-in lets a
//! client register itself (`codezal mcp login <name>`), those that take an API key in a header, and those that
//! want an OAuth app of the person's own, whose client id codezal keeps apart from the server's entry. A service
//! may still turn away a client or an address it has not approved; its sign-in then says so. Slack is left out:
//! its apps come back only to `https` addresses, and a sign-in on this computer comes back to `http`.

use std::sync::OnceLock;

use rune::{El, Tx, col, icon, row, text, text_input};
use serde::Deserialize;
use serde_json::json;
use session_view::palette::Pal;

use super::calls::Call;
use super::catalog_words;
use super::logos::logo;
use super::services::Server;
use super::view::{button, card, marked_line, note, style, value};
use super::words;
use crate::host::Host;
use crate::icons;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    /// Signs in through the browser, with `codezal mcp login`.
    Oauth,
    /// Asks nothing.
    None,
    /// Takes an API key as `Authorization: Bearer <key>`.
    Token,
    /// Signs in like `Oauth`, with an OAuth app the person makes at the service, as the service does not let
    /// codezal register itself.
    Client,
}

#[derive(Debug, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub url: String,
    pub auth: Auth,
    pub category: String,
    #[serde(default)]
    pub featured: bool,
    /// Where the service's OAuth apps are made, for `Client`.
    #[serde(default)]
    pub help: Option<String>,
    /// What to ask for, for `Client`: what the service offers may be more than its apps are given.
    #[serde(default)]
    pub scope: Option<String>,
    /// Services one app serves, such as Google's.
    #[serde(default)]
    pub family: Option<String>,
    /// The host of the app's address, for a service that allows plain `http` only for `localhost`.
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default, rename = "secretOptional")]
    pub secret_optional: bool,
}

impl Entry {
    /// The address the service's app is registered with, which its sign-in comes back to.
    pub fn redirect(&self) -> String {
        format!(
            "http://{}:{}/callback",
            self.host.as_deref().unwrap_or("127.0.0.1"),
            codezal_protocol::MCP_CALLBACK_PORT
        )
    }

    /// Whether its sign-in happens with `codezal mcp login`.
    fn signs_in(&self) -> bool {
        matches!(self.auth, Auth::Oauth | Auth::Client)
    }
}

/// The broad groups the filter offers, each holding several kinds of work, so the row of choices fits.
const GROUPS: [(&str, &[&str]); 5] = [
    ("work", &["projects", "docs", "meetings", "automation"]),
    ("customers", &["messaging", "sales", "support", "marketing"]),
    ("software", &["dev", "monitoring", "web"]),
    ("creative", &["design", "media"]),
    ("business", &["finance", "hr", "analytics"]),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    Featured,
    All,
    Group(&'static str),
}

pub fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/services/catalog.json")).unwrap_or_default()
    })
}

/// An address as it is compared: the same server written with a trailing slash or in capitals is one server.
fn address(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// The catalog service a listed server is, by its address.
pub fn of(what: &str) -> Option<&'static Entry> {
    let at = address(what);
    entries().iter().find(|e| address(&e.url) == at)
}

fn group_of(category: &str) -> Option<&'static str> {
    GROUPS
        .iter()
        .find(|(_, kinds)| kinds.contains(&category))
        .map(|(g, _)| *g)
}

/// The entries the filter or the search picks, by name.
fn shown(filter: Filter, find: &str) -> Vec<&'static Entry> {
    let q = find.trim().to_lowercase();
    let mut out: Vec<&Entry> = entries()
        .iter()
        .filter(|e| {
            if !q.is_empty() {
                // A search looks through the whole catalog, whatever the filter.
                return e.name.to_lowercase().contains(&q)
                    || e.id.contains(&q)
                    || catalog_words::service_category(&e.category)
                        .to_lowercase()
                        .contains(&q);
            }
            match filter {
                Filter::Featured => e.featured,
                Filter::All => true,
                Filter::Group(g) => group_of(&e.category) == Some(g),
            }
        })
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// The server listed with an app of the person's own that `e` can share: one of its family.
fn shared_app<'a>(list: &'a [Server], e: &Entry) -> Option<&'a Server> {
    let family = e.family.as_deref()?;
    list.iter()
        .find(|sv| sv.own_app && of(&sv.what).and_then(|f| f.family.as_deref()) == Some(family))
}

/// Adds a service that needs nothing written; a service that takes a key or an app opens fields for it in its row.
fn add(s: &mut Host, id: &str) {
    let Some(e) = entries().iter().find(|e| e.id == id) else {
        return;
    };
    let st = &mut s.settings.services;
    if st.sending {
        return;
    }
    let fields = matches!(e.auth, Auth::Token | Auth::Client);
    if fields && st.keying.as_deref() != Some(id) {
        st.keying = Some(e.id.clone());
        st.key = rune::TextEdit::new("");
        st.client_id = rune::TextEdit::new("");
        st.catalog_error = None;
        return;
    }
    let params = match e.auth {
        Auth::Token => {
            let key = st.key.text.trim();
            if key.is_empty() {
                st.catalog_error = Some(catalog_words::key_needed().to_owned());
                return;
            }
            json!({
                "name": e.id,
                "url": e.url,
                "headers": { "Authorization": format!("Bearer {key}") },
            })
        }
        Auth::Client => match own_app_params(e, &st.client_id.text, &st.key.text) {
            Ok(params) => params,
            Err(why) => {
                st.catalog_error = Some(why.to_owned());
                return;
            }
        },
        Auth::Oauth | Auth::None => json!({ "name": e.id, "url": e.url }),
    };
    send(s, e, params);
}

/// The request that adds `e` with the person's OAuth app, or why it cannot be sent.
fn own_app_params(
    e: &Entry,
    client_id: &str,
    secret: &str,
) -> Result<serde_json::Value, &'static str> {
    let (client_id, secret) = (client_id.trim(), secret.trim());
    if client_id.is_empty() {
        return Err(catalog_words::client_id_needed());
    }
    if secret.is_empty() && !e.secret_optional {
        return Err(catalog_words::client_secret_needed());
    }
    let mut app = serde_json::Map::new();
    app.insert("clientId".into(), json!(client_id));
    if !secret.is_empty() {
        app.insert("clientSecret".into(), json!(secret));
    }
    if let Some(scope) = &e.scope {
        app.insert("scope".into(), json!(scope));
    }
    if let Some(host) = &e.host {
        app.insert("host".into(), json!(host));
    }
    Ok(json!({ "name": e.id, "url": e.url, "oauthClient": app }))
}

/// Adds a service of a family with the app already kept for another of it.
fn add_shared(s: &mut Host, id: &str, other: &str) {
    let Some(e) = entries().iter().find(|e| e.id == id) else {
        return;
    };
    if s.settings.services.sending {
        return;
    }
    let mut app = json!({ "sameAs": other });
    if let (Some(scope), Some(app)) = (&e.scope, app.as_object_mut()) {
        app.insert("scope".into(), json!(scope));
    }
    send(
        s,
        e,
        json!({ "name": e.id, "url": e.url, "oauthClient": app }),
    );
}

fn send(s: &mut Host, e: &Entry, params: serde_json::Value) {
    let st = &mut s.settings.services;
    st.sending = true;
    st.adding = Some(e.id.clone());
    st.catalog_error = None;
    super::call(s, Call::McpAdd { params });
}

/// A one-line field under a row.
fn input(
    p: &Pal,
    key: String,
    edit: &rune::TextEdit,
    hint: &str,
    secure: bool,
    get: fn(&mut Host) -> &mut rune::TextEdit,
    id: &str,
) -> El {
    let id = id.to_owned();
    let mut field = text_input(edit, style(13.0, 400.0))
        .key(key)
        .single_line()
        .label(hint.to_owned())
        .placeholder(hint.to_owned(), p.faint)
        .color(p.text)
        .on_edit(get)
        .on_submit(move |s: &mut Host, tx: &mut Tx| {
            add(s, &id);
            tx.instant();
        })
        .grow(1.0)
        .min_w(0.0);
    if secure {
        field = field.secure();
    }
    row()
        .grow(1.0)
        .min_w(0.0)
        .h(30.0)
        .px(11.0)
        .radius(9.0)
        .center_y()
        .fill(p.bg_base)
        .border(1.0, p.border)
        .child(field)
}

fn add_button(p: &Pal, e: &Entry) -> El {
    let id = e.id.clone();
    button(p, &format!("catalog-fields-add-{}", e.id), words::add()).on_press_tx(
        move |s: &mut Host, tx: &mut Tx| {
            add(s, &id);
            tx.instant();
        },
    )
}

/// What a service that takes a key or an app asks for, under its row.
fn fields(s: &Host, p: &Pal, e: &Entry) -> El {
    let st = &s.settings.services;
    let id = e.id.as_str();
    let box_ = col()
        .key(format!("catalog-fields-{id}"))
        .w_full()
        .px(18.0)
        .pb(14.0)
        .gap(10.0);
    if e.auth == Auth::Token {
        return box_.child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(input(
                    p,
                    format!("catalog-key-{id}"),
                    &st.key,
                    catalog_words::key_hint(),
                    true,
                    |s| &mut s.settings.services.key,
                    id,
                ))
                .child(add_button(p, e)),
        );
    }
    let mut links = row().w_full().gap(8.0).flex_wrap();
    if let Some(help) = e.help.clone() {
        links = links.child(
            button(
                p,
                &format!("catalog-help-{id}"),
                catalog_words::open_app_page(),
            )
            .on_press_tx(move |_: &mut Host, tx: &mut Tx| {
                let _ = tx.open_url(&help);
            }),
        );
    }
    if let Some(other) = shared_app(&st.list, e) {
        let (id, other) = (e.id.clone(), other.name.clone());
        let label = catalog_words::use_app_of(&other);
        links = links.child(
            button(p, &format!("catalog-shared-{id}"), &label).on_press_tx(
                move |s: &mut Host, tx: &mut Tx| {
                    add_shared(s, &id, &other);
                    tx.instant();
                },
            ),
        );
    }
    let secret_hint = if e.secret_optional {
        catalog_words::client_secret_optional_hint()
    } else {
        catalog_words::client_secret_hint()
    };
    box_.child(note(p, catalog_words::own_app_about(&e.redirect())))
        .child(links)
        .child(row().w_full().child(input(
            p,
            format!("catalog-client-id-{id}"),
            &st.client_id,
            catalog_words::client_id_hint(),
            false,
            |s| &mut s.settings.services.client_id,
            id,
        )))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(input(
                    p,
                    format!("catalog-client-secret-{id}"),
                    &st.key,
                    secret_hint,
                    true,
                    |s| &mut s.settings.services.key,
                    id,
                ))
                .child(add_button(p, e)),
        )
}

fn entry_row(s: &Host, p: &Pal, e: &'static Entry) -> Vec<El> {
    let st = &s.settings.services;
    let listed: Option<&Server> = st
        .list
        .iter()
        .find(|sv| of(&sv.what).is_some_and(|f| f.id == e.id));
    let mut about = vec![catalog_words::service_category(&e.category).to_owned()];
    let control = match listed {
        Some(sv) => {
            if e.signs_in() {
                about.push(if sv.signed_in {
                    words::signed_in().to_owned()
                } else {
                    catalog_words::login_with(&sv.name)
                });
            }
            value(p, catalog_words::service_added())
        }
        None if st.adding.as_deref() == Some(&e.id) => value(p, words::adding()),
        None => {
            match e.auth {
                Auth::Token => about.push(catalog_words::needs_key().to_owned()),
                Auth::Client => about.push(catalog_words::needs_app().to_owned()),
                Auth::Oauth | Auth::None => {}
            }
            if st.keying.as_deref() == Some(&e.id) {
                // The key's field has its own Add; this one closes the field.
                button(p, &format!("catalog-cancel-{}", e.id), words::cancel()).on_press_tx(
                    |s: &mut Host, tx: &mut Tx| {
                        let st = &mut s.settings.services;
                        st.keying = None;
                        st.key = rune::TextEdit::new("");
                        st.client_id = rune::TextEdit::new("");
                        st.catalog_error = None;
                        tx.instant();
                    },
                )
            } else {
                let id = e.id.clone();
                button(p, &format!("catalog-add-{}", e.id), words::add()).on_press_tx(
                    move |s: &mut Host, tx: &mut Tx| {
                        add(s, &id);
                        tx.instant();
                    },
                )
            }
        }
    };
    let mark = logo(p, st.logos.as_ref(), Some(&e.id), &e.name, 32.0);
    let line = marked_line(
        p,
        &format!("catalog-{}", e.id),
        Some(mark),
        &e.name,
        Some(&about.join(" · ")),
        control,
    );
    if listed.is_none() && st.keying.as_deref() == Some(&e.id) && st.adding.is_none() {
        vec![col().w_full().child(line).child(fields(s, p, e))]
    } else {
        vec![line]
    }
}

fn chip(p: &Pal, key: &str, label: &str, on: bool, to: Filter) -> El {
    let mut c = row()
        .key(key.to_owned())
        .h(28.0)
        .px(11.0)
        .radius(8.0)
        .center()
        .border(1.0, if on { p.border } else { p.border_muted })
        .hover(p.hover)
        .child(
            text(label.to_owned())
                .font(style(13.0, if on { 500.0 } else { 400.0 }))
                .color(if on { p.text } else { p.muted }),
        );
    if on {
        c = c.fill(p.layer2);
    }
    c.on_press_tx(move |s: &mut Host, tx: &mut Tx| {
        s.settings.services.filter = to;
        tx.instant();
    })
}

fn search(s: &Host, p: &Pal) -> El {
    row()
        .key("catalog-search-box")
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .radius(8.0)
        .center_y()
        .fill(p.layer1)
        .border(1.0, p.border_muted)
        .child(icon(&icons::SEARCH, 14.0).color(p.faint))
        .child(
            text_input(&s.settings.services.find, style(13.0, 400.0))
                .key("catalog-search")
                .single_line()
                .label(catalog_words::catalog_search())
                .placeholder(catalog_words::catalog_search(), p.faint)
                .color(p.text)
                .on_edit(|s: &mut Host| &mut s.settings.services.find)
                .grow(1.0)
                .min_w(0.0),
        )
}

pub fn view(s: &Host, p: &Pal) -> El {
    let st = &s.settings.services;
    let searching = !st.find.text.trim().is_empty();
    let mut chips = row()
        .key("catalog-filters")
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .child(chip(
            p,
            "catalog-featured",
            catalog_words::featured(),
            !searching && st.filter == Filter::Featured,
            Filter::Featured,
        ))
        .child(chip(
            p,
            "catalog-all",
            catalog_words::all(),
            !searching && st.filter == Filter::All,
            Filter::All,
        ));
    for (g, _) in GROUPS {
        chips = chips.child(chip(
            p,
            &format!("catalog-group-{g}"),
            catalog_words::service_group(g),
            !searching && st.filter == Filter::Group(g),
            Filter::Group(g),
        ));
    }
    let rows: Vec<El> = shown(st.filter, &st.find.text)
        .into_iter()
        .flat_map(|e| entry_row(s, p, e))
        .collect();
    let list = if rows.is_empty() {
        note(p, catalog_words::catalog_none())
    } else {
        card(p, "catalog", rows)
    };
    let mut out = col()
        .key("section-catalog")
        .w_full()
        .gap(11.0)
        .child(
            text(catalog_words::catalog().to_owned())
                .font(style(14.0, 600.0))
                .color(p.text),
        )
        .child(search(s, p))
        .child(chips);
    // Above the list, so it is in sight whichever row was pressed in a long one.
    if let Some(e) = &st.catalog_error {
        out = out.child(text(e.clone()).font(style(13.0, 400.0)).color(p.danger));
    }
    out.child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_has_one_id_a_web_address_and_a_group() {
        let all = entries();
        assert!(all.len() > 100, "the catalog did not read");
        let mut ids: Vec<&str> = all.iter().map(|e| e.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        for e in all {
            assert!(e.url.starts_with("https://"), "{}", e.id);
            assert!(!e.id.contains(char::is_whitespace), "{}", e.id);
            assert!(group_of(&e.category).is_some(), "{}", e.category);
        }
        assert!(all.iter().any(|e| e.featured));
    }

    #[test]
    fn a_service_that_wants_an_app_says_where_to_make_it() {
        for e in entries().iter().filter(|e| e.auth == Auth::Client) {
            assert!(
                e.help.as_deref().is_some_and(|h| h.starts_with("https://")),
                "{}",
                e.id
            );
            assert!(e.redirect().starts_with("http://"), "{}", e.id);
        }
        assert!(entries().iter().all(|e| e.id != "slack"));
        let google: Vec<_> = entries()
            .iter()
            .filter(|e| e.family.as_deref() == Some("google"))
            .collect();
        assert!(google.len() > 1 && google.iter().all(|e| e.scope.is_some()));
    }

    #[test]
    fn an_app_is_sent_with_the_service_s_scope_and_host() {
        let x = entries().iter().find(|e| e.id == "x").unwrap();
        let v = own_app_params(x, " id ", "").unwrap();
        assert_eq!(v["oauthClient"]["clientId"], "id");
        assert!(v["oauthClient"].get("clientSecret").is_none());
        assert_eq!(v["oauthClient"]["scope"], x.scope.clone().unwrap());
        let hubspot = entries().iter().find(|e| e.id == "hubspot").unwrap();
        assert!(own_app_params(hubspot, "id", " ").is_err());
        let v = own_app_params(hubspot, "id", "s").unwrap();
        assert_eq!(v["oauthClient"]["host"], "localhost");
        assert!(own_app_params(hubspot, "", "s").is_err());
    }

    #[test]
    fn a_listed_server_is_known_by_its_address() {
        assert_eq!(
            of("https://MCP.linear.app/mcp/").map(|e| e.id.as_str()),
            Some("linear")
        );
        assert!(of("npx -y @modelcontextprotocol/server-filesystem .").is_none());
    }

    #[test]
    fn a_search_looks_through_every_group() {
        let found = shown(Filter::Featured, "  LINE ");
        assert!(found.iter().any(|e| e.id == "linear"));
        assert!(
            shown(Filter::Group("software"), "")
                .iter()
                .all(|e| group_of(&e.category) == Some("software"))
        );
        assert_eq!(shown(Filter::All, "").len(), entries().len());
    }
}
