//! Connection: the model providers codezal knows and where each one's key comes from. A key typed here goes to
//! codezal, which checks it with the provider and keeps it in its key file; the window keeps no copy of it.

use rune::{El, TextEdit, Tx, col, row, text_input};
use serde_json::Value;
use session_view::palette::Pal;

use super::calls::Call;
use super::view::{button, line, note, section, style};
use super::words;
use crate::host::Host;

#[derive(Clone, Debug, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// The environment variable its key can come from.
    pub env: String,
    /// Where its key comes from now: `saved`, `env`, `client`, `none`, or `free` when it needs none.
    pub key: String,
    pub active: bool,
    /// It was added here, at an address of the person's, rather than read from codezal's config file.
    pub added: bool,
    /// The last characters of its spare keys, in the order they are tried after the first; codezal sends no more
    /// of them.
    pub spares: Vec<String>,
}

#[derive(Default)]
pub struct State {
    pub list: Vec<Provider>,
    pub key_file: Option<String>,
    pub loading: bool,
    /// The provider whose key is being typed.
    pub connecting: Option<String>,
    /// The key being typed joins the provider's keys as a spare rather than taking the first one's place.
    pub spare: bool,
    pub key: TextEdit,
    /// A key was sent and its check has not come back.
    pub checking: bool,
    /// What the last check or listing said, for the person to read.
    pub notice: Option<String>,
    pub error: Option<String>,
    /// The provider being added at an address of the person's.
    pub other: super::add_provider::Form,
    /// The added provider whose Remove was pressed once; the second press removes it.
    pub removing: Option<String>,
    /// The provider with spares whose Disconnect was pressed once: the second press forgets every key it has.
    pub disconnecting: Option<String>,
    /// The spare, by provider and place, whose Remove was pressed once.
    pub removing_spare: Option<(String, usize)>,
    /// The subscriptions and other agents, read as the page opens.
    pub agents: Vec<crate::agents::Choice>,
}

impl Provider {
    /// The spares this page may remove: only those kept in codezal's key file, where Remove takes them out. A
    /// provider whose keys come from its `apiKeyCommand` reads as `env` and lists that command's other lines as
    /// spares, which are not codezal's to remove.
    fn removable_spares(&self) -> &[String] {
        if self.key == "saved" {
            &self.spares
        } else {
            &[]
        }
    }
}

/// Reads codezal's list of providers.
pub fn providers(v: &Value) -> Vec<Provider> {
    v["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p["providerId"].as_str()?.to_owned();
            Some(Provider {
                name: p["name"].as_str().unwrap_or(&id).to_owned(),
                env: p["envVar"].as_str().unwrap_or_default().to_owned(),
                // Codezal says `none` of one it calls with no key, such as a local server, and gives nothing for one
                // that has no key.
                key: match p["key"].as_str() {
                    Some("none") => "free",
                    Some(k) => k,
                    None => "none",
                }
                .to_owned(),
                active: p["active"].as_bool().unwrap_or(false),
                added: p["added"].as_bool().unwrap_or(false),
                spares: p["spareKeys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|k| k.as_str().map(str::to_owned))
                    .collect(),
                id,
            })
        })
        .collect()
}

pub fn enter(s: &mut Host) {
    let st = &mut s.settings.connection;
    st.agents = crate::agents::choices();
    st.removing = None;
    st.disconnecting = None;
    st.removing_spare = None;
    s.settings.connection.loading = true;
    super::call(s, super::calls::Call::Providers);
}

pub fn listed(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.connection;
    st.loading = false;
    match r {
        Ok(v) => {
            st.list = providers(&v);
            st.key_file = v.get("authFile").and_then(Value::as_str).map(str::to_owned);
            st.error = None;
        }
        Err(e) => st.error = Some(e),
    }
}

pub fn logged_in(s: &mut Host, provider: String, r: Result<Value, String>) {
    let st = &mut s.settings.connection;
    st.checking = false;
    match r {
        Ok(v) => {
            st.connecting = None;
            st.spare = false;
            st.error = None;
            st.notice = v
                .get("warning")
                .and_then(Value::as_str)
                .map(|w| format!("{provider}: {w}"));
            providers_changed(s);
        }
        Err(e) => st.error = Some(e),
    }
}

pub fn logged_out(s: &mut Host, r: Result<Value, String>) {
    if let Err(e) = r {
        s.settings.connection.error = Some(e);
    }
    providers_changed(s);
}

/// The models offered change with the providers that can be called: they are read again, and so is the list.
pub fn providers_changed(s: &mut Host) {
    s.settings.model.model = None;
    s.choices.stale = true;
    crate::models::forget(s);
    enter(s);
}

fn send_key(s: &mut Host, tx: &mut Tx) {
    let st = &mut s.settings.connection;
    let Some(provider) = st.connecting.clone() else {
        return;
    };
    let key = st.key.text.trim().to_owned();
    // The field lets go of the key at once; codezal has the only copy from here.
    st.key = TextEdit::new("");
    if key.is_empty() {
        return;
    }
    st.checking = true;
    st.error = None;
    st.notice = None;
    let spare = st.spare;
    super::call(
        s,
        Call::Login {
            provider,
            key,
            spare,
        },
    );
    tx.instant();
}

fn close_key_field(s: &mut Host) {
    let st = &mut s.settings.connection;
    st.connecting = None;
    st.spare = false;
    st.key = TextEdit::new("");
}

/// Opens the key field under provider `id`, for its first key or, with `spare`, for one more.
fn open_key_field(s: &mut Host, id: &str, spare: bool, tx: &mut Tx) {
    let st = &mut s.settings.connection;
    st.connecting = Some(id.to_owned());
    st.spare = spare;
    st.key = TextEdit::new("");
    st.error = None;
    tx.focus("provider-key", false);
    tx.instant();
}

fn key_field(s: &Host, p: &Pal) -> El {
    let st = &s.settings.connection;
    let placeholder = if st.spare {
        words::spare_placeholder()
    } else {
        words::key_placeholder()
    };
    let mut field = row().w_full().px(18.0).pb(14.0).gap(8.0).center_y().child(
        text_input(&st.key, style(13.0, 400.0))
            .key("provider-key")
            .single_line()
            .secure()
            .label(placeholder)
            .placeholder(placeholder, p.faint)
            .color(p.text)
            .on_edit(|s: &mut Host| &mut s.settings.connection.key)
            .on_submit(send_key)
            .on_escape(|s: &mut Host, tx: &mut Tx| {
                close_key_field(s);
                tx.instant();
            })
            .grow(1.0)
            .min_w(0.0)
            .h(30.0)
            .px(11.0)
            .radius(9.0)
            .fill(p.bg_base)
            .border(1.0, p.border),
    );
    if st.checking {
        field = field.child(super::view::value(p, words::checking()));
    } else {
        field = field
            .child(button(p, "provider-cancel", words::cancel()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    close_key_field(s);
                    tx.instant();
                },
            ))
            .child(button(p, "provider-save", words::save()).on_press_tx(send_key));
    }
    field
}

/// Disconnect, which asks again when the provider has spares, as it forgets them too.
fn disconnect_control(s: &Host, p: &Pal, pr: &Provider) -> El {
    let id = pr.id.clone();
    let asked = s.settings.connection.disconnecting.as_deref() == Some(pr.id.as_str());
    let has_spares = !pr.spares.is_empty();
    let press = button(
        p,
        &format!("disconnect-{id}"),
        if asked {
            words::disconnect_all()
        } else {
            words::disconnect()
        },
    )
    .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
        let st = &mut s.settings.connection;
        if has_spares && st.disconnecting.as_deref() != Some(id.as_str()) {
            st.disconnecting = Some(id.clone());
        } else {
            st.disconnecting = None;
            super::call(
                s,
                Call::Logout {
                    provider: id.clone(),
                    spare: None,
                },
            );
        }
        tx.instant();
    });
    if !asked {
        return press;
    }
    row()
        .gap(8.0)
        .child(
            button(p, &format!("disconnect-cancel-{}", pr.id), words::cancel()).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.settings.connection.disconnecting = None;
                    tx.instant();
                },
            ),
        )
        .child(press)
}

/// One spare key, by its last characters, with a Remove that asks again.
fn spare_row(s: &Host, p: &Pal, pr: &Provider, index: usize, hint: &str) -> El {
    let id = pr.id.clone();
    let asked = s.settings.connection.removing_spare.as_ref() == Some(&(pr.id.clone(), index));
    let press = button(
        p,
        &format!("spare-remove-{}-{index}", pr.id),
        if asked {
            words::remove_confirm()
        } else {
            words::remove()
        },
    )
    .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
        let st = &mut s.settings.connection;
        if st.removing_spare.as_ref() == Some(&(id.clone(), index)) {
            st.removing_spare = None;
            super::call(
                s,
                Call::Logout {
                    provider: id.clone(),
                    spare: Some(index),
                },
            );
        } else {
            st.removing_spare = Some((id.clone(), index));
        }
        tx.instant();
    });
    let control = if asked {
        row()
            .gap(8.0)
            .child(
                button(
                    p,
                    &format!("spare-cancel-{}-{index}", pr.id),
                    words::cancel(),
                )
                .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                    s.settings.connection.removing_spare = None;
                    tx.instant();
                }),
            )
            .child(press)
    } else {
        press
    };
    line(
        p,
        &format!("spare-{}-{index}", pr.id),
        &words::spare_key(index + 1),
        Some(hint),
        control,
    )
}

fn provider_row(s: &Host, p: &Pal, pr: &Provider) -> El {
    let st = &s.settings.connection;
    let mut about = words::key_source(&pr.key, &pr.env);
    if !pr.spares.is_empty() {
        about = format!("{about} · {}", words::spares(pr.spares.len()));
    }
    if pr.active {
        about = format!("{about} · {}", words::active());
    }
    let id = pr.id.clone();
    let typing = st.connecting.as_deref() == Some(&pr.id);
    let control = match pr.key.as_str() {
        // One added here goes with its key; forgetting the key alone would leave it unusable.
        _ if pr.added => super::add_provider::remove_control(s, p, pr),
        "saved" => disconnect_control(s, p, pr),
        "none" if !typing => button(p, &format!("connect-{id}"), words::connect())
            .on_press_tx(move |s: &mut Host, tx: &mut Tx| open_key_field(s, &id, false, tx)),
        _ => rune::el(),
    };
    // Spares join a key kept in codezal's key file; one from the environment is not codezal's to add to.
    let control = if pr.key == "saved" && !typing {
        let id = pr.id.clone();
        row()
            .gap(8.0)
            .child(
                button(p, &format!("spare-add-{}", pr.id), words::add_spare())
                    .on_press_tx(move |s: &mut Host, tx: &mut Tx| open_key_field(s, &id, true, tx)),
            )
            .child(control)
    } else {
        control
    };
    let head = line(
        p,
        &format!("provider-{}", pr.id),
        &pr.name,
        Some(&about),
        control,
    );
    let mut out = col().w_full().child(head);
    for (i, hint) in pr.removable_spares().iter().enumerate() {
        out = out.child(spare_row(s, p, pr, i, hint));
    }
    if typing {
        out = out.child(key_field(s, p));
    }
    out
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let st = &s.settings.connection;
    let mut out = super::subscriptions::view(s, p);
    if st.list.is_empty() {
        out.push(note(p, if st.loading { words::loading() } else { "—" }));
    } else {
        let rows = st.list.iter().map(|pr| provider_row(s, p, pr)).collect();
        out.push(section(p, "providers", words::providers(), rows));
    }
    out.push(super::add_provider::view(s, p));
    out.push(super::picked::search(s, p));
    out.extend(super::picked::error(s, p));
    if let Some(n) = &st.notice {
        out.push(note(p, n.clone()));
    }
    if let Some(e) = &st.error {
        out.push(
            rune::text(e.clone())
                .font(style(13.0, 400.0))
                .color(p.danger),
        );
    }
    if let Some(file) = st.key_file.clone() {
        let shown = file.clone();
        out.push(section(
            p,
            "keys",
            words::keys_file(),
            vec![line(
                p,
                "key-file",
                words::keys_file(),
                Some(&words::keys_file_about(&shown)),
                button(p, "reveal-key-file", words::reveal()).on_press_tx(
                    move |_s: &mut Host, tx: &mut Tx| {
                        let _ = tx.reveal_path(&file);
                    },
                ),
            )],
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn the_providers_codezal_lists_are_read_with_where_their_keys_come_from() {
        let v = json!({"providers": [
            {"providerId": "anthropic", "name": "Anthropic", "envVar": "ANTHROPIC_API_KEY", "key": "env", "active": true},
            {"providerId": "openai", "key": null},
            {"providerId": "lab", "name": "Lab", "key": "none", "added": true},
            {"providerId": "deepseek", "key": "saved", "spareKeys": ["…0002", "…0003"]},
            {"providerId": "cmd", "key": "env", "spareKeys": ["…0005"]},
            {"name": "no id"}
        ], "authFile": "/h/auth.json"});
        let list = super::providers(&v);
        assert_eq!(list.len(), 5);
        assert!(list[0].active && list[0].key == "env" && !list[0].added);
        assert_eq!(
            (list[1].name.as_str(), list[1].key.as_str()),
            ("openai", "none")
        );
        assert!(list[2].added && list[2].key == "free");
        assert!(list[0].spares.is_empty());
        assert_eq!(list[3].spares, ["…0002", "…0003"]);
        assert_eq!(list[3].removable_spares(), ["…0002", "…0003"]);
        // Keys a command prints are listed, but Remove would take another key out of the key file.
        assert_eq!(list[4].spares, ["…0005"]);
        assert!(list[4].removable_spares().is_empty());
    }
}
