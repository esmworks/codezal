//! The composer's choices for the chat it sends to: the project folder, the permission mode, the model and how
//! hard it thinks. In a chat they are its session's. On the home screen there is no chat yet, so a session is
//! opened ahead for the folder and its choices are shown and set; the first message then goes to that session.
//! A session nobody writes to leaves nothing behind, and opening it early also starts its MCP servers before the
//! first message rather than with it.

use opencode_kit::model::{ModelRef, NoticeKind};
use rune::{El, PopupAnchor, PopupItem, PopupMenu, Tx, el, icon, row, spacer, text};
use serde_json::Value;
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::host::Host;
use crate::settings::model::{Choice, choices};
use crate::{icons, sidebar, words};

/// What a session can be set to, as codezal gave it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choices {
    pub mode: Option<Choice>,
    pub model: Option<Choice>,
    pub thinking: Option<Choice>,
}

impl Choices {
    /// Reads a session's `modes` and `configOptions`, as `session/new` and `session/load` give them.
    pub fn read(state: &Value) -> Choices {
        let mut c = Choices::default();
        c.options(&state["configOptions"]);
        let modes = &state["modes"];
        if let Some(list) = modes["availableModes"].as_array() {
            c.mode = Some(Choice {
                id: "mode".into(),
                current: modes["currentModeId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                options: list
                    .iter()
                    .filter_map(|m| {
                        let id = m["id"].as_str()?.to_owned();
                        // Codezal's modes have names in the window's language; another agent's keep its own.
                        let mut name = words::mode_name(&id);
                        if name == id {
                            name = m["name"].as_str().unwrap_or(&id).to_owned();
                        }
                        Some((id, name))
                    })
                    .collect(),
            });
        }
        c
    }

    /// Takes the options codezal lists now, keeping what it did not list again.
    fn options(&mut self, options: &Value) {
        for choice in choices(options) {
            match choice.id.as_str() {
                "model" => self.model = Some(choice),
                "thinking" => self.thinking = Some(choice),
                _ => {}
            }
        }
    }

    fn get_mut(&mut self, config: &str) -> Option<&mut Choice> {
        match config {
            "mode" => self.mode.as_mut(),
            "model" => self.model.as_mut(),
            "thinking" => self.thinking.as_mut(),
            _ => None,
        }
    }
}

/// The session opened ahead for the home screen's folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Ahead {
    #[default]
    None,
    Opening {
        cwd: String,
    },
    Ready {
        session: String,
        cwd: String,
        choices: Box<Choices>,
    },
    /// It could not be opened; tried again only for another folder, or once the settings change what it would get.
    Failed {
        cwd: String,
    },
}

#[derive(Default)]
pub struct State {
    pub ahead: Ahead,
    /// The open chat's session and its choices.
    pub open: Option<(String, Choices)>,
    /// Picks sent and not answered yet; a message waits for them, so it runs with what was picked.
    busy: u32,
    held: Option<String>,
    /// Picks sent, by session and option, with the value each had before.
    sent: Vec<(String, String, String)>,
    /// Why the last pick did not take.
    pub error: Option<String>,
    /// The settings changed what a session would be offered; the one opened ahead is opened again.
    pub stale: bool,
}

/// Opens a session ahead for the home screen's folder, once the agent of new chats is ready and nothing else is
/// on its way.
pub fn tick(s: &mut Host) {
    let_go_stale(s);
    if s.pool.own.is_none() || s.agent_trouble().is_some() || !s.fresh() || s.wanted.is_some() {
        return;
    }
    if s.cwd.is_empty() {
        return;
    }
    let here = s.cwd.clone();
    let again = match &s.choices.ahead {
        Ahead::None => true,
        Ahead::Opening { cwd } | Ahead::Failed { cwd } => *cwd != here,
        Ahead::Ready { session, cwd, .. } => {
            if *cwd == here {
                false
            } else {
                let session = session.clone();
                s.ask(Ask::Close { session });
                true
            }
        }
    };
    if again {
        s.choices.ahead = Ahead::Opening { cwd: here.clone() };
        s.ask(Ask::Prepare { cwd: here });
    }
}

/// Lets go of the session opened ahead once the settings changed what it would get, at once rather than when the
/// agent of new chats is ready: a message sent while a newly picked agent starts must not go to the session the
/// one before opened. One on its way is let go of too: its answer, when it comes, finds it no longer asked for and
/// closes it.
pub fn let_go_stale(s: &mut Host) {
    if std::mem::take(&mut s.choices.stale)
        && let Ahead::Ready { session, .. } = std::mem::take(&mut s.choices.ahead)
    {
        s.ask(Ask::Close { session });
    }
}

/// The session opened ahead for this folder, handed to the first message: it becomes the open chat.
pub fn take_ahead(s: &mut Host) -> Option<String> {
    match &s.choices.ahead {
        Ahead::Ready { cwd, .. } if *cwd == s.cwd => {}
        _ => return None,
    }
    let Ahead::Ready {
        session, choices, ..
    } = std::mem::take(&mut s.choices.ahead)
    else {
        return None;
    };
    s.choices.open = Some((session.clone(), *choices));
    Some(session)
}

/// Whether the session for the home screen's folder was opened ahead, could not be, or will not be asked for: with
/// no folder, or with the agent of new chats stopped.
pub fn settled(s: &Host) -> bool {
    s.cwd.is_empty()
        || s.pool.get(s.chat_agent.as_deref()).is_some_and(|r| r.gone)
        || matches!(&s.choices.ahead, Ahead::Ready { cwd, .. } | Ahead::Failed { cwd } if *cwd == s.cwd)
}

/// Whether the session for this folder is on its way, so a message waits for it instead of opening another.
pub fn coming(s: &Host) -> bool {
    matches!(&s.choices.ahead, Ahead::Opening { cwd } if *cwd == s.cwd)
}

/// Keeps a message back while a pick is on its way; true when it was kept.
pub fn hold(s: &mut Host, text: &str) -> bool {
    if s.choices.busy == 0 {
        return false;
    }
    s.choices.held = Some(text.to_owned());
    true
}

/// The answer to [`Ask::Prepare`] from agent `from` (Codezal's own for `None`). One from an agent new chats no
/// longer start on was asked for before a switch, and is closed like one for a folder the window has left.
pub fn prepared(
    s: &mut Host,
    from: Option<&str>,
    cwd: String,
    result: Result<(String, Value), String>,
) {
    let mine = from == s.chat_agent.as_deref();
    let asked = mine && matches!(&s.choices.ahead, Ahead::Opening { cwd: c } if *c == cwd);
    match result {
        Ok((session, state)) if asked && cwd == s.cwd => {
            s.choices.ahead = Ahead::Ready {
                session: session.clone(),
                cwd,
                choices: Box::new(Choices::read(&state)),
            };
            // A model picked for it before it was there is set before any message goes to it.
            crate::models::apply_wanted(s, &session);
            // A message sent while it was on its way goes to it now.
            if s.opening
                && s.session.is_none()
                && let Some(text) = s.queued.take()
            {
                s.opening = false;
                s.send(text);
            }
        }
        Ok((session, _)) => {
            // Asked for a folder the window has left since.
            s.ask(Ask::Close { session });
            if asked {
                s.choices.ahead = Ahead::None;
            }
        }
        Err(why) => {
            eprintln!("codezal-desktop: could not open a session ahead for {cwd}: {why}");
            if !mine {
                return;
            }
            if asked {
                s.models.wanted = None;
                s.choices.ahead = Ahead::Failed { cwd: cwd.clone() };
                // A subscription's program that is signed out says so here, with how to sign in, before anything
                // is typed rather than after.
                if cwd == s.cwd {
                    s.choices.error = Some(why);
                }
            }
            // A message that waited for it opens its session the usual way, which says what went wrong.
            if s.opening && s.session.is_none() && s.queued.is_some() && cwd == s.cwd {
                s.ask(Ask::New { cwd });
            }
        }
    }
}

/// A chat was opened: its choices are the ones shown.
pub fn opened(s: &mut Host, session: &str, state: &Value) {
    s.choices.open = Some((session.to_owned(), Choices::read(state)));
}

/// The choices of the session the composer sends to, and its id.
pub fn current(s: &Host) -> Option<(&str, &Choices)> {
    match &s.session {
        Some(id) => s
            .choices
            .open
            .as_ref()
            .filter(|(open, _)| open == id)
            .map(|(open, c)| (open.as_str(), c)),
        None => match &s.choices.ahead {
            Ahead::Ready {
                session,
                cwd,
                choices,
            } if *cwd == s.cwd => Some((session.as_str(), choices)),
            _ => None,
        },
    }
}

pub fn current_mut<'a>(s: &'a mut Host, session: &str) -> Option<&'a mut Choices> {
    if let Some((open, c)) = &mut s.choices.open
        && open == session
    {
        return Some(c);
    }
    match &mut s.choices.ahead {
        Ahead::Ready {
            session: ahead,
            choices,
            ..
        } if ahead == session => Some(choices),
        _ => None,
    }
}

/// The answer to [`Ask::Configure`].
pub fn configured(
    s: &mut Host,
    session: String,
    config: String,
    value: String,
    result: Result<Value, String>,
) {
    s.choices.busy = s.choices.busy.saturating_sub(1);
    match result {
        Ok(v) => {
            s.choices.error = None;
            // The value it had before the pick, which the window shows as soon as it is made.
            let before = s
                .choices
                .sent
                .iter()
                .position(|(at, c, _)| *at == session && *c == config)
                .map(|i| s.choices.sent.remove(i).2);
            if let Some(c) = current_mut(s, &session) {
                // The mode is not among the options codezal lists back, so it is set here.
                if config == "mode" {
                    if let Some(m) = c.get_mut("mode") {
                        m.current = value;
                    }
                } else if let Some(options) = v.get("configOptions") {
                    c.options(options);
                }
            }
            let after =
                current_mut(s, &session).and_then(|c| c.get_mut(&config).map(|c| c.clone()));
            if let (Some(before), Some(after)) = (before, after) {
                mark(s, &session, &before, &after);
            }
        }
        Err(why) => {
            s.choices
                .sent
                .retain(|(at, c, _)| !(*at == session && *c == config));
            s.choices.error = Some(why);
        }
    }
    if s.choices.busy == 0
        && let Some(text) = s.choices.held.take()
    {
        s.send(text);
    }
}

/// The open chat says where a pick changed what it runs with, so a reply reads against the model and mode it had.
/// A chat with nothing in it yet needs no such line.
fn mark(s: &mut Host, session: &str, before: &str, after: &Choice) {
    if before == after.current
        || s.session.as_deref() != Some(session)
        || s.fold.transcript.messages.is_empty()
    {
        return;
    }
    let model = |id: &str| ModelRef {
        id: id.to_owned(),
        ..ModelRef::default()
    };
    let kind = match after.id.as_str() {
        "model" => NoticeKind::Model {
            model: model(&after.current),
            previous: Some(model(before)),
        },
        "mode" => NoticeKind::Text(words::mode_switched(&name_of(after))),
        "thinking" => NoticeKind::Text(words::thinking_switched(&words::thinking_level(
            &after.current,
        ))),
        _ => return,
    };
    s.fold.marker(kind);
}

fn name_of(c: &Choice) -> String {
    c.options
        .iter()
        .find(|(v, _)| *v == c.current)
        .map_or_else(|| c.current.clone(), |(_, n)| n.clone())
}

/// Sets `config` of `session` to `value`, from `previous`.
pub fn set(s: &mut Host, session: &str, config: &str, value: &str, previous: &str) {
    s.choices.busy += 1;
    s.choices
        .sent
        .push((session.to_owned(), config.to_owned(), previous.to_owned()));
    s.ask(Ask::Configure {
        session: session.to_owned(),
        config: config.to_owned(),
        value: value.to_owned(),
    });
}

/// The menu of one of the session's choices, under its button.
/// Opens the list of the composer's choice `config` ("model", "mode" or "thinking"), as its chip does.
pub fn open(s: &mut Host, config: &'static str, tx: &mut Tx) {
    if config == "model" {
        crate::models::toggle(s, tx);
    } else {
        pick(s, config, tx);
    }
}

fn pick(s: &mut Host, config: &'static str, tx: &mut Tx) {
    let Some((session, choices)) = current(s) else {
        return;
    };
    let session = session.to_owned();
    let choice = match config {
        "mode" => choices.mode.clone(),
        "model" => choices.model.clone(),
        _ => choices.thinking.clone(),
    };
    let Some(choice) = choice else { return };
    let mut menu = PopupMenu::new();
    for (value, name) in &choice.options {
        let name = match config {
            "thinking" => words::thinking_level(value),
            _ => name.clone(),
        };
        menu = menu.item(PopupItem::new(value.clone(), name).checked(*value == choice.current));
    }
    tx.popup_menu(
        menu,
        PopupAnchor::Key(format!("composer-{config}")),
        move |s: &mut Host, picked, tx: &mut Tx| {
            let Some(picked) = picked else { return };
            if picked == choice.current {
                return;
            }
            // Shown at once; the answer brings back what codezal made of it.
            if let Some(c) = current_mut(s, &session).and_then(|c| c.get_mut(config)) {
                c.current = picked.to_owned();
            }
            set(s, &session, config, picked, &choice.current);
            tx.instant();
        },
    );
}

/// A button showing a choice, which opens its menu.
fn chip(
    p: &Pal,
    config: &'static str,
    glyph: Option<&'static rune::Icon>,
    label: String,
    tint: rune::Color,
) -> El {
    row()
        .key(format!("composer-{config}"))
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(7.0)
        .center_y()
        .hover(p.hover)
        .children(glyph.map(|g| icon(g, 14.0).color(tint)))
        .child(
            text(label)
                .font(crate::settings::view::style(13.0, 400.0))
                .color(tint)
                .truncate()
                .max_w(220.0)
                .min_w(0.0),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(p.faint))
        .on_press_tx(move |s: &mut Host, tx: &mut Tx| open(s, config, tx))
}

/// The amber that marks running tools without asking: a caution, not an error.
pub(crate) fn caution(p: &Pal) -> rune::Color {
    let hex = if p.dark { "#f0a830ff" } else { "#b86e00ff" };
    rune::color::hex(hex).unwrap_or(p.danger)
}

/// The model's name without the provider codezal adds once more than one is connected.
fn short_model(choice: &Choice) -> String {
    let name = choice
        .options
        .iter()
        .find(|(v, _)| *v == choice.current)
        .map_or(choice.current.as_str(), |(_, n)| n.as_str());
    let name = name.split(" · ").next().unwrap_or(name);
    // An id it has no name for shows without its provider.
    name.rsplit("::").next().unwrap_or(name).to_owned()
}

/// The composer's toolbar: add, the permission mode, then the model and how hard it thinks by the send button.
pub fn toolbar(s: &Host, p: &Pal) -> Vec<El> {
    let mut items = vec![session_view::composer::attach_button::<Host>(p)];
    let Some((_, c)) = current(s) else {
        items.push(spacer().key("room").h(28.0).min_w(0.0));
        // On the home screen the model list is also how to start with another agent, so it stays at hand while
        // no session could be opened, as when a subscription is signed out.
        if s.fresh() && !coming(s) {
            let label = match (s.peer().filter(|p| !p.codezal), &s.chat_agent) {
                (Some(peer), _) => peer.title.clone(),
                (None, Some(name)) => name.clone(),
                (None, None) => words::no_models().to_owned(),
            };
            items.push(chip(p, "model", None, label, p.muted));
        }
        return items;
    };
    if let Some(mode) = &c.mode {
        let (glyph, tint) = match mode.current.as_str() {
            "full-access" => (&icons::CIRCLE_ALERT, caution(p)),
            "plan" => (&icons::LIST, p.muted),
            _ => (&icons::SHIELD_CHECK, p.muted),
        };
        let name = mode
            .options
            .iter()
            .find(|(id, _)| *id == mode.current)
            .map_or_else(|| words::mode_name(&mode.current), |(_, n)| n.clone());
        items.push(chip(p, "mode", Some(glyph), name, tint));
    }
    items.extend(crate::panel::background::chip(s, p));
    items.extend(crate::worktree::chip(s, p));
    items.push(spacer().key("room").h(28.0).min_w(0.0));
    items.extend(crate::context::ring(s, p));
    // Another agent does the work by its own rules, which Codezal's modes and guards do not reach: its name says
    // whose they are.
    if let Some(peer) = s.peer().filter(|p| !p.codezal) {
        items.push(
            text(peer.title.clone())
                .key("composer-agent")
                .font(crate::settings::view::style(13.0, 400.0))
                .color(p.muted)
                .truncate()
                .max_w(180.0)
                .min_w(0.0),
        );
    }
    if let Some(model) = &c.model {
        let label = if model.current.is_empty() {
            words::no_models().to_owned()
        } else {
            short_model(model)
        };
        items.push(chip(p, "model", None, label, p.text));
    }
    if let Some(thinking) = &c.thinking {
        items.push(chip(
            p,
            "thinking",
            Some(&icons::BRAIN),
            words::thinking_level(&thinking.current),
            p.text,
        ));
    }
    items
}

/// Why the last pick did not take, under the toolbar.
pub fn trouble(s: &Host, p: &Pal) -> Option<El> {
    let why = s.choices.error.as_ref()?;
    Some(
        el().key("composer-trouble").px(14.0).pb(8.0).child(
            text(why.clone())
                .font(crate::settings::view::style(12.0, 400.0))
                .color(p.danger)
                .wrap()
                .w_full(),
        ),
    )
}

/// The folders to start a chat in: the sidebar's, then a dialog for another.
pub fn pick_project(s: &mut Host, tx: &mut Tx) {
    let mut menu = PopupMenu::new();
    for path in sidebar::folders(s) {
        let name = sidebar::folder_name(&path).to_owned();
        menu = menu.item(PopupItem::new(path.clone(), name).checked(path == s.cwd));
    }
    menu = menu
        .separator()
        .item(PopupItem::new("open-folder", words::open_folder()));
    tx.popup_menu(
        menu,
        PopupAnchor::Key("project-chip".into()),
        |s: &mut Host, picked, tx: &mut Tx| match picked {
            Some("open-folder") => sidebar::pick_folder(tx),
            Some(path) if path != s.cwd => sidebar::new_chat_in(s, path, tx),
            _ => {}
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_sessions_state_gives_its_mode_model_and_thinking() {
        let state = json!({
            "modes": {"currentModeId": "ask", "availableModes": [{"id": "full-access"}, {"id": "ask"}, {"id": "plan"}]},
            "configOptions": [
                {"id": "model", "currentValue": "a::m1", "options": [{"value": "a::m1", "name": "m1 · A"}, {"value": "b::m2", "name": "m2 · B"}]},
                {"id": "thinking", "currentValue": "default", "options": [{"value": "default", "name": "Default"}, {"value": "max", "name": "max"}]}
            ]
        });
        let c = Choices::read(&state);
        assert_eq!(c.mode.as_ref().map(|m| m.current.as_str()), Some("ask"));
        assert_eq!(c.mode.as_ref().map(|m| m.options.len()), Some(3));
        let model = c.model.expect("model");
        assert_eq!(short_model(&model), "m1");
        assert_eq!(c.thinking.map(|t| t.options.len()), Some(2));
    }

    #[test]
    fn another_agent_s_modes_keep_the_names_it_gives() {
        let state = json!({
            "modes": {"currentModeId": "acceptEdits", "availableModes": [
                {"id": "acceptEdits", "name": "Accept edits"}, {"id": "plan", "name": "Plan it"}, {"id": "bare"}
            ]}
        });
        let mode = Choices::read(&state).mode.expect("mode");
        assert_eq!(
            mode.options[0],
            ("acceptEdits".into(), "Accept edits".into())
        );
        // A mode Codezal knows by that id keeps the window's own name for it.
        assert_eq!(mode.options[1], ("plan".into(), words::mode_name("plan")));
        assert_eq!(mode.options[2], ("bare".into(), "bare".into()));
    }

    #[test]
    fn a_session_opened_ahead_is_taken_only_from_the_agent_new_chats_start_on() {
        let mut s = Host::for_test("/p");
        s.chat_agent = Some("claude".into());
        s.choices.ahead = Ahead::Opening { cwd: "/p".into() };
        // Asked of Codezal's own before the switch: not this one's.
        prepared(&mut s, None, "/p".into(), Ok(("z1".into(), json!({}))));
        assert_eq!(s.choices.ahead, Ahead::Opening { cwd: "/p".into() });
        prepared(&mut s, None, "/p".into(), Err("no key".into()));
        assert!(s.choices.error.is_none());
        prepared(
            &mut s,
            Some("claude"),
            "/p".into(),
            Ok(("c1".into(), json!({}))),
        );
        assert!(matches!(&s.choices.ahead, Ahead::Ready { session, .. } if session == "c1"));
    }

    #[test]
    fn a_switch_lets_go_of_the_session_opened_ahead_before_the_new_agent_is_ready() {
        let mut s = Host::for_test("/p");
        s.choices.ahead = Ahead::Ready {
            session: "z1".into(),
            cwd: "/p".into(),
            choices: Box::default(),
        };
        s.use_agent(Some("claude".into()));
        assert_eq!(s.choices.ahead, Ahead::None);
        assert!(take_ahead(&mut s).is_none());
    }

    #[test]
    fn opening_a_chat_of_another_agent_lets_go_of_the_session_opened_ahead() {
        for ahead in [
            Ahead::Opening { cwd: "/p".into() },
            Ahead::Ready {
                session: "c1".into(),
                cwd: "/p".into(),
                choices: Box::default(),
            },
        ] {
            let mut s = Host::for_test("/p");
            s.chat_agent = Some("claude".into());
            s.new_agent = Some("claude".into());
            s.pool.sessions.insert("g1".into(), "gemini".into());
            s.choices.ahead = ahead;
            s.open_session("g1", "/p");
            assert_eq!(s.choices.ahead, Ahead::None);
            assert_eq!(s.chat_agent.as_deref(), Some("gemini"));
        }
    }

    #[test]
    fn a_model_codezal_has_no_name_for_shows_without_its_provider() {
        let model = Choice {
            id: "model".into(),
            current: "local::local-model".into(),
            options: vec![],
        };
        assert_eq!(short_model(&model), "local-model");
    }

    /// A host with chat `s1` open, a turn run in it, and set to `state`.
    fn chat(state: Value) -> Host {
        let mut s = Host::for_test("/p");
        s.session = Some("s1".into());
        s.fold = crate::fold::Fold::new("s1");
        s.fold.user("hi", 0);
        s.fold.end(crate::fold::Ended::Done, 1);
        s.choices.open = Some(("s1".into(), Choices::read(&state)));
        s
    }

    fn last(s: &Host) -> Option<&NoticeKind> {
        match s.fold.transcript.messages.last() {
            Some(opencode_kit::model::Message::Notice(n)) => Some(&n.kind),
            _ => None,
        }
    }

    #[test]
    fn a_picked_model_leaves_a_line_from_the_one_before() {
        let options = json!([{"value": "a", "name": "A"}, {"value": "b", "name": "B"}]);
        let mut s = chat(
            json!({"configOptions": [{"id": "model", "currentValue": "a", "options": options}]}),
        );
        // The window shows the pick at once, as the menu does, so the value before comes with the pick.
        s.choices.busy = 1;
        s.choices
            .sent
            .push(("s1".into(), "model".into(), "a".into()));
        let answer =
            json!({"configOptions": [{"id": "model", "currentValue": "b", "options": options}]});
        configured(&mut s, "s1".into(), "model".into(), "b".into(), Ok(answer));
        match last(&s) {
            Some(NoticeKind::Model { model, previous }) => {
                assert_eq!(model.id, "b");
                assert_eq!(previous.as_ref().map(|p| p.id.as_str()), Some("a"));
            }
            k => panic!("{k:?}"),
        }
        assert!(s.choices.sent.is_empty());
    }

    #[test]
    fn a_picked_mode_is_said_and_a_refused_one_is_not() {
        let state = json!({"modes": {"currentModeId": "full-access", "availableModes": [{"id": "full-access"}, {"id": "ask"}]}});
        let mut s = chat(state);
        s.choices
            .sent
            .push(("s1".into(), "mode".into(), "full-access".into()));
        configured(
            &mut s,
            "s1".into(),
            "mode".into(),
            "ask".into(),
            Err("no".into()),
        );
        assert!(!matches!(last(&s), Some(NoticeKind::Text(_))));
        assert!(s.choices.sent.is_empty());
        s.choices
            .sent
            .push(("s1".into(), "mode".into(), "full-access".into()));
        configured(
            &mut s,
            "s1".into(),
            "mode".into(),
            "ask".into(),
            Ok(json!({})),
        );
        assert_eq!(
            last(&s),
            Some(&NoticeKind::Text(words::mode_switched(&words::mode_name(
                "ask"
            ))))
        );
    }

    #[test]
    fn an_empty_chat_gets_no_line() {
        let state = json!({"modes": {"currentModeId": "full-access", "availableModes": [{"id": "full-access"}, {"id": "ask"}]}});
        let mut s = chat(state);
        s.fold = crate::fold::Fold::new("s1");
        s.choices
            .sent
            .push(("s1".into(), "mode".into(), "full-access".into()));
        configured(
            &mut s,
            "s1".into(),
            "mode".into(),
            "ask".into(),
            Ok(json!({})),
        );
        assert!(s.fold.transcript.messages.is_empty());
    }
}
