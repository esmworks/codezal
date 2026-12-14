//! Codezal's desktop window: a conversation with the agent beside the folder's other conversations.
//!
//!   codezal-desktop [--cwd DIR] [--codezal PATH] [--session ID] [--prompt TEXT] [--theme light|dark] [--lang ID]
//!
//! It runs `codezal acp` (from `--codezal`, `CODEZAL_BIN`, beside this program, or on the PATH) and talks to it
//! over ACP, so it sees what an editor or the terminal UI sees. With `--agent NAME` it runs instead the ACP agent
//! that entry of `agents` in codezal's config file names, or that subscription, and offers only what that agent
//! says it has; without it, the one picked last under Settings › Connection. With `--snap FILE` it draws one frame without a
//! window; `--settle` waits first for what `--prompt` or `--session` started, and `--replay FILE` draws recorded
//! updates (one ACP `session/update` a line) without an agent, with `--subagent CALL` the page of the subagent that
//! call started. The theme follows the system unless `--theme` says,
//! and the language follows the system's unless `--lang` names one.

// A release started from Explorer would otherwise open a console window beside its own. A debug build keeps the
// console, where its messages go.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod agent;
mod agents;
mod alert;
mod attach;
mod away;
mod cards;
mod choices;
mod compose;
mod context;
mod cursors;
mod detached;
mod find;
mod fold;
mod goal;
mod handoff;
mod home;
mod host;
mod icons;
mod launch;
mod models;
mod notify;
mod open_in;
mod panel;
mod pool;
mod popup;
mod proc;
mod prompts;
mod quote;
mod rail;
mod record;
mod replies;
mod reply_pictures;
mod review;
mod search;
mod settings;
mod side;
mod sidebar;
mod steer;
mod subagent;
mod suggest;
mod theme;
mod tool;
mod trace;
mod turn_files;
mod update;
mod welcome;
mod words;
mod worktree;

use std::time::Duration;

use chrono::Timelike;
use rune::{App, AppSpec, Cx, El, Key, KeyEvent, MenuItem, Tx, Waker, col, el, row, text};
use session_view::TimelineHost;
use session_view::composer::dock as composer_dock;
use session_view::palette::{Pal, pal};

use crate::host::Host;

pub(crate) fn arg(flag: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.windows(2).find_map(|w| match w {
        [f, value] if f == flag => Some(value.clone()),
        _ => None,
    })
}

fn init() -> Host {
    let asked = arg("--cwd");
    // The program's own folder counts as no choice only when the folder was not asked for.
    let exe_dir = asked
        .is_none()
        .then(|| std::env::current_exe().ok())
        .flatten()
        .and_then(|e| Some(e.parent()?.display().to_string()));
    let cwd = asked
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|d| d.display().to_string())
        })
        .unwrap_or_else(|| "/".into());
    let kept = sidebar::saved::Saved::load(sidebar::saved::path().as_deref()).folders;
    let home = codezal_store::home_dir().map(|h| h.display().to_string());
    let mut s = Host::new(launch::folder(
        &cwd,
        &kept,
        home.as_deref(),
        exe_dir.as_deref(),
    ));
    s.name = first_name();
    if let Some(path) = arg("--replay") {
        // A recording that cannot be read stops the capture with the reason, as it always did.
        if let Err(why) = replay(&mut s, &path) {
            eprintln!("codezal-desktop: {why}");
            std::process::exit(1);
        }
    }
    s
}

/// The first word of the account's full name, as the system has it.
#[cfg(target_os = "macos")]
fn first_name() -> Option<String> {
    let out = std::process::Command::new("id").arg("-F").output().ok()?;
    let full = String::from_utf8(out.stdout).ok()?;
    full.split_whitespace().next().map(str::to_owned)
}

/// The first word of the account's full name: the first part of the comment field of its passwd entry, asked of
/// `getent` so accounts from a directory service count too.
#[cfg(target_os = "linux")]
fn first_name() -> Option<String> {
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty())?;
    let out = std::process::Command::new("getent")
        .args(["passwd", &user])
        .output()
        .ok()?;
    let entry = String::from_utf8(out.stdout).ok()?;
    let gecos = entry.lines().next()?.split(':').nth(4)?;
    gecos
        .split(',')
        .next()?
        .split_whitespace()
        .next()
        .map(str::to_owned)
}

/// Windows keeps the full name with the account, and asking for it needs the network for a domain account; the
/// greeting goes without a name there.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn first_name() -> Option<String> {
    None
}

/// Recorded updates drawn as one finished turn after the prompt that started them, so a capture does not depend
/// on an agent or a provider.
fn replay(s: &mut Host, path: &str) -> Result<(), String> {
    let lines = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut fold = fold::Fold::new("replay");
    let mut at = s.now_ms;
    if let Some(p) = arg("--prompt") {
        fold.user(&p, at);
    }
    for line in lines.lines().filter(|l| !l.trim().is_empty()) {
        let v: serde_json::Value =
            serde_json::from_str(line).map_err(|e| format!("{line}: {e}"))?;
        // A recording keeps whole notifications; a bare update works too.
        let update = serde_json::from_value(v.get("update").cloned().unwrap_or(v))
            .map_err(|e| format!("{line}: {e}"))?;
        at += 400;
        s.now_ms = at;
        subagent::note(s, "replay", &update);
        fold.apply(&update, at);
    }
    fold.end(fold::Ended::Done, at + 400);
    s.session = Some("replay".into());
    s.fold = fold;
    if let Some(call) = arg("--subagent") {
        subagent::show(s, &call);
    }
    s.status = None;
    s.settled = true;
    Ok(())
}

fn setup(s: &mut Host, waker: Waker) {
    s.waker = Some(waker.clone());
    s.view.setup(waker.clone(), rune::is_headless());
    theme::register();
    // The composer's words and the window's own come from the same locale.
    opencode_i18n::set_locale(&settings::language(arg("--lang"), &s.settings.prefs));
    s.art = Some(home::Art::load(waker.clone()));
    find::setup(s, waker.clone());
    open_in::setup(s);
    notify::setup(waker.clone());
    if arg("--replay").is_some() {
        return;
    }
    // Codezal's own agent always runs: it keeps the list of chats and the providers. A chat on another agent starts
    // that one beside it.
    s.pool
        .start_own(codezal_client::Launch::codezal(agents::codezal()), waker);
    s.new_agent = agents::at_start(s.settings.prefs.agent.as_deref());
    s.chat_agent = s.new_agent.clone();
    s.ensure_agent();
    // Opened once the list says which folder it belongs to: the agent runs its tools there.
    s.wanted = arg("--session");
    s.opening |= s.wanted.is_some();
    if let Some(text) = arg("--prompt") {
        s.send(text);
    }
}

fn poll(s: &mut Host, now: f64, tx: &mut Tx) -> bool {
    s.clock = now;
    s.now_ms = host::now_ms();
    let wake = s.waker.clone();
    let cwd = s.cwd.clone();
    let changed = s.drain()
        | s.panel.poll(&cwd, wake.as_ref())
        | panel::background::tick(s, tx)
        | panel::browser::tick(s, tx)
        | settings::poll(s, tx)
        | search::tick(s)
        | suggest::tick(s)
        | sidebar::seen(s)
        | find::poll(s, tx)
        | open_in::tick(s)
        | reply_pictures::tick(s)
        | notify::tick(s, tx)
        | update::tick(s)
        | steer::tick(s, tx)
        | worktree::poll(s, tx);
    choices::tick(s);
    prompts::tick(s);
    away::tick(s, tx);
    let changed = cards::tick(s, tx) | subagent::tick(s, tx) | changed;
    if changed {
        tx.instant();
    }
    changed | session_view::poll(s, now, tx)
}

/// Over the whole window while files are dragged over it: where they go once let go.
fn drop_hint(p: &Pal, words: &str) -> El {
    el().key("drop-hint")
        .pin(Some(8.0), Some(8.0), Some(8.0), Some(8.0))
        .radius(12.0)
        .border(2.0, p.ring)
        .fill(p.scrim)
        .center()
        .child(
            text(words.to_owned())
                .font(settings::view::style(15.0, 500.0))
                .color(p.text)
                .px(16.0)
                .py(10.0)
                .radius(10.0)
                .fill(p.layer2),
        )
}

fn view(s: &Host, cx: &mut Cx<Host>) -> El {
    session_view::scroller::set_device_scale(cx.env().scale);
    theme::register();
    session_view::themes::set_active(theme::ID);
    let p: &Pal = pal(s.settings.dark(cx.env().system_dark));
    if s.settings.open {
        // The settings take the whole window; the question before a chat is deleted still shows over them.
        return row()
            .key("window")
            .w_full()
            .h_full()
            .fill(p.bg_base)
            .child(settings::view(s, p))
            .children(session_view::overlays(s, p, cx))
            .children(sidebar::overlays(s, p))
            .children(popup::overlay(s, p));
    }
    let main = if s.on_home() {
        home::view(s, p, chrono::Local::now().hour()).child(
            el().pin(None, Some(sidebar::BUTTON_TOP), Some(10.0), None)
                .child(panel::toggle(p, s.panel.open)),
        )
    } else {
        chat(
            s,
            p,
            cx.window_size().0 - s.sidebar.room(),
            cx.window_size().1,
        )
    };
    let mut window = row().key("window").w_full().h_full().fill(p.bg_base);
    if !s.sidebar.saved.hidden {
        window = window.child(sidebar::view(s, p));
    }
    if !(s.panel.open && s.panel.full) {
        window = window.child(main);
    }
    if s.panel.open {
        let room = cx.window_size().0 - s.sidebar.room();
        // Filling the window, the panel is as wide as the room it takes.
        let width = if s.panel.full {
            room
        } else {
            panel::width(s, room)
        };
        window = window.child(panel::view(s, p, width));
    }
    if s.attach.over_composer {
        window = window.child(drop_hint(p, attach::drop_words()));
    } else if s.sidebar.dropping {
        window = window.child(drop_hint(p, words::drop_folder()));
    } else if s.attach.dropping {
        window = window.child(drop_hint(p, attach::drop_words()));
    }
    window
        // A folder dragged in from the file manager becomes a project; files alone go to the composer, and so does
        // anything let go on the composer itself, which takes it first.
        .on_drop_files(|s: &mut Host, paths, tx: &mut Tx| {
            if sidebar::has_folder(paths) {
                sidebar::dropped(s, paths, tx);
            } else {
                attach::dropped(s, paths, tx);
            }
        })
        .accepts_drag(|s: &Host, paths| sidebar::has_folder(paths) || attach::takes_drop(s, paths))
        .on_drop_hover(|s: &mut Host, over, tx: &mut Tx| {
            let folder = over && tx.drag_paths().is_some_and(sidebar::has_folder);
            let files = over && !folder;
            if s.sidebar.dropping != folder || s.attach.dropping != files {
                s.sidebar.dropping = folder;
                s.attach.dropping = files;
                tx.instant();
            }
        })
        // A paste while a terminal has the keyboard goes to its shell.
        .on_paste(|s: &mut Host, text: &str, tx: &mut Tx| {
            if !s.settings.open
                && let Some(panel::Tab::Terminal(id)) = s.panel.active
                && let Some(t) = s.panel.terms.iter_mut().find(|t| t.id == id && t.focused)
            {
                t.paste(text);
                tx.instant();
            }
        })
        // With the column away, its button stays beside the window's own; drawn last so the panel never covers it.
        .children(s.sidebar.saved.hidden.then(|| {
            el().pin(
                Some(sidebar::TOGGLE_LEFT),
                Some(sidebar::BUTTON_TOP),
                None,
                None,
            )
            .child(sidebar::toggle(p, true))
        }))
        .children(session_view::overlays(s, p, cx))
        .children(sidebar::overlays(s, p))
        .children(models::overlay(s, p, cx.window_size()))
        .children(search::overlay(s, p))
        .children(suggest::overlay(s, p))
        .children(quote::overlay(s, p, cx))
        .children(notify::overlay(s, p))
        .children(popup::overlay(s, p))
}

/// An open chat: its timeline above the composer, and the cards beside it when the chat area has `room` for them.
fn chat(s: &Host, p: &Pal, room: f32, height: f32) -> El {
    // A subagent's page stands where its chat does, with its bar in the composer's place.
    let page = subagent::open(s);
    let session = page.unwrap_or(s.session_id());
    let body = s
        .with_transcript(session, |t| {
            session_view::timeline_area(s, p, session, Some(t), Vec::new(), None)
        })
        .unwrap_or_else(|| session_view::timeline_area(s, p, session, None, Vec::new(), None));
    let chat = col().key("chat").w_full().max_w(860.0).h_full().child(body);
    let chat = match page {
        Some(call) => chat.child(subagent::view::dock(s, p, call)),
        None => chat
            .children(review::card(s, p))
            .children(goal::strip(s, p))
            .children(alert::strip(s, p, 37.0))
            .child(attach::drop_target(composer_dock(s, p))),
    };
    let title = match page {
        Some(call) => subagent::child(s, call)
            .map(|c| c.title.clone())
            .unwrap_or_default(),
        None => s
            .fold
            .title
            .clone()
            .or_else(|| sidebar::title(s, session))
            .unwrap_or_default(),
    };
    // With the column away, the title starts past the window's buttons and the column's.
    let left = if s.sidebar.saved.hidden {
        sidebar::TOGGLE_LEFT + 28.0 + 12.0
    } else {
        20.0
    };
    // A bar of its own above the timeline, so the panel's button never sits on a message.
    let head = row()
        .key("chat-head")
        .w_full()
        .h(sidebar::BAR_H)
        .pl(left)
        .pr(10.0)
        .gap(8.0)
        .center_y()
        .child(
            rune::text(title)
                .font(rune::TextStyle::new(15.0, 600.0))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(page.is_none().then(|| find::bar(s, p)).flatten())
        .children(side::button(s, p))
        .child(open_in::button(s, p))
        .child(panel::toggle(p, s.panel.open));
    col()
        .key("main")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(p.bg_base)
        .child(head)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(
                    // The map of the chat's turns stands in a strip on the left that the chat keeps clear.
                    el().grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .pl(rail::STRIP)
                        .pr(rail::STRIP)
                        .center()
                        .child(chat)
                        // The map is of the chat's turns, not the subagent's.
                        .children(page.is_none().then(|| rail::view(s, p)).flatten())
                        .children(side::panel(s, p, height)),
                )
                .children(cards::shown(s, room).then(|| cards::column(s, p))),
        )
}

/// ⌘N starts a new chat wherever the focus is; ⌘B puts the sidebar away or brings it back, ⌘G opens or closes the
/// panel, ⇧⌘G shows the folder's changes, ⌘J a terminal, ⌘F finds in the chat, and ⌘, the settings, which Escape
/// closes again.
fn on_key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command(',') {
        settings::toggle(s, tx);
        return true;
    }
    if s.settings.open {
        if ev.key == Key::Escape {
            settings::close(s, tx);
            return true;
        }
        if ev.is_command('n') {
            settings::close(s, tx);
        } else {
            // The panel is not on screen behind the settings, so its keys wait.
            return false;
        }
    }
    if subagent::key(s, ev, tx) || find::key(s, ev, tx) {
        return true;
    }
    if ev.mods.cmd && matches!(ev.key, Key::Command('g' | 'G')) {
        if ev.mods.shift {
            let (cwd, wake) = (s.cwd.clone(), s.waker.clone());
            s.panel.show(panel::Tab::Changes, &cwd, wake.as_ref());
        } else {
            s.toggle_panel();
        }
        tx.instant();
        return true;
    }
    if ev.is_command('b') {
        s.sidebar.toggle();
        tx.instant();
        return true;
    }
    if ev.is_command('o') {
        sidebar::pick_folder(tx);
        return true;
    }
    if ev.is_command('k') {
        search::toggle(s, tx);
        return true;
    }
    if ev.is_command('j') {
        panel::toggle_terminal(s, tx);
        tx.instant();
        return true;
    }
    if ev.is_command('n') {
        s.new_session();
        tx.focus("composer", false);
        tx.instant();
        return true;
    }
    false
}

/// How the window rasterises text. Rune's macOS default grows every glyph the way CoreText's font smoothing does, which
/// on the light theme turns dark body text heavy and soft-edged; without that growth the text keeps its design weight
/// and reads crisp, as a web page with `-webkit-font-smoothing: antialiased` does. Other systems keep Rune's default.
fn text_rendering() -> rune::FontSmoothing {
    if cfg!(target_os = "macos") {
        rune::FontSmoothing::Off
    } else {
        rune::FontSmoothing::default()
    }
}

fn main() {
    // Opened from Finder, the Dock or a Linux launcher, the window has the session's bare PATH; codezal's tools need
    // the shell's.
    if launch::wants_shell_path()
        && let Some(path) = launch::shell_path()
    {
        // SAFETY: nothing else runs yet: the window, the agent's runtime and their threads start after this.
        unsafe { std::env::set_var("PATH", path) };
    }
    // The menu is made before the window, so it takes the language and theme kept from the last run now.
    let prefs = settings::prefs::Prefs::load(settings::prefs::path().as_deref());
    opencode_i18n::set_locale(&settings::language(arg("--lang"), &prefs));
    // Run from a bare binary there is no bundle to take an icon from, and the Dock would show a terminal's; this is
    // the icon Codezal has always had.
    if let Err(e) = rune::set_app_icon(&include_bytes!("../assets/app-icon.png")[..]) {
        eprintln!("codezal-desktop: {e}");
    }
    let spec = AppSpec {
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Codezal", (1200.0, 820.0), init, view)
    };
    let settings_item =
        MenuItem::new(settings::words::settings_menu(), settings::toggle).id("codezal.settings");
    // A shortcut that does not parse leaves the item without one rather than stopping the app.
    let settings_item = match "mod+comma".parse() {
        Ok(shortcut) => settings_item.key_equivalent(shortcut),
        Err(e) => {
            eprintln!("codezal-desktop: {e}");
            settings_item
        }
    };
    App::new(spec)
        .gpu_backend(rune::GpuBackend::Metal)
        // The window's own buttons centred in the band the chat's title and the panel's tabs are centred in.
        .chrome(rune::Chrome {
            traffic_lights: Some(sidebar::LIGHTS),
            ..rune::Chrome::DEFAULT
        })
        .font_smoothing(text_rendering())
        .color_scheme(prefs.theme.scheme())
        .menu_item(settings_item)
        .on_popup_menu(popup::take)
        // A headless capture with --settle waits for the turn or the session asked for at start, and on the home
        // screen for its session opened ahead, which brings the composer's choices.
        .settle_ready(Duration::from_secs(90), |s: &Host| {
            s.settled && (!s.on_home() || choices::settled(s))
        })
        .run();
}
