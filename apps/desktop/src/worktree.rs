//! A new chat's own git worktree. The home screen opens a session ahead in the project's folder, so its models and
//! modes show before anything is typed; when the chat is to have a worktree, its first message waits while one is
//! made off the window's thread, the session opened ahead is let go of, and the chat's session opens in the
//! worktree with the picks made on the one let go of. Any agent then works there without knowing.
//!
//! In a chat that works in a worktree the composer shows its branch; its menu brings the work back to the branch it
//! came from, keeps the branch without the folder, throws both away, or asks the agent to commit what it left, since
//! a merge needs commits whose message says what the work was. A worktree that changed nothing is removed when its
//! chat is left. Whether new chats get one is the setting every Codezal front end shares (see
//! [`codezal_worktree::Use`]); asked each time, the home screen has a box for it.

use codezal_worktree::{Made, Refused, Use};
use opencode_kit::model::NoticeKind;
use rune::{El, PopupAnchor, PopupItem, PopupMenu, Tx, el, icon, row, text};
use session_view::palette::Pal;

use crate::agent::Ask;
use crate::choices::Choices;
use crate::host::Host;
use crate::icons;
use crate::panel::work::Pending;
use crate::words::pick;

/// What the window keeps about worktrees.
#[derive(Default)]
pub struct State {
    /// The setting, read at the start and changed in the settings.
    pub setting: Use,
    /// Asked each time: whether the home screen's box is ticked for the next chat.
    pub ticked: bool,
    /// Counts the chats the window moved to, so a worktree made for one left since is not given to another.
    chat: u64,
    /// The new chat goes on without a worktree: none could be made for its folder.
    skip: bool,
    /// The worktree on its way for the new chat, and which chat it is for.
    making: Option<(u64, Pending<Result<Made, String>>)>,
    /// The picks made on the session opened ahead, set again on the one opened in the worktree.
    carry: Option<Choices>,
    /// Said in the chat once its first message is in.
    note: Option<String>,
    /// Where the open chat's worktree stands, and the folder it was read for.
    pub here: Option<(String, codezal_worktree::State)>,
    /// The folder last read, found to be a worktree or not, so it is read once rather than every frame.
    read_for: Option<String>,
    /// The open chat's worktree is to be read again, as after a turn.
    stale: bool,
    reading: Option<(String, Pending<Option<codezal_worktree::State>>)>,
    /// A merge, a keep or a throw-away on its way.
    finishing: Option<Finishing>,
}

/// A merge, a keep or a throw-away on its way: for chat `session`, which goes back to `project` once it is done,
/// with the line to say.
struct Finishing {
    session: String,
    project: String,
    job: Pending<Result<String, Refused>>,
}

impl State {
    pub fn load() -> State {
        State {
            setting: crate::sidebar::saved::home()
                .map(|h| Use::load(&h))
                .unwrap_or_default(),
            ..State::default()
        }
    }
}

/// Whether `cwd` is inside one of Codezal's worktrees, from its path alone.
fn inside(cwd: &str) -> bool {
    codezal_worktree::project_of(cwd) != cwd
}

/// Whether the new chat moves into a worktree with its first message.
fn wanted(s: &Host) -> bool {
    let on = match s.worktree.setting {
        Use::Always => true,
        Use::Ask => s.worktree.ticked,
        Use::Never => false,
    };
    on && !s.worktree.skip && !s.cwd.is_empty() && !inside(&s.cwd)
}

/// The first message of a new chat that is to have a worktree: kept while the worktree is made. True when it was
/// kept.
pub fn moving(s: &mut Host, text: &str) -> bool {
    if !wanted(s) {
        return false;
    }
    s.queued = Some(text.to_owned());
    s.opening = true;
    if s.worktree.making.is_none() {
        let project = std::path::PathBuf::from(&s.cwd);
        let job = Pending::spawn(s.waker.as_ref(), move || codezal_worktree::make(&project));
        s.worktree.making = Some((s.worktree.chat, job));
    }
    true
}

/// The worktree came for the chat waiting for it: the chat's session opens there. One that could not be made
/// leaves the chat in the folder, said when the folder is in a repository at all.
fn made(s: &mut Host, result: Result<Made, String>) {
    match result {
        Ok(made) => {
            // The session opened ahead is in the folder; its picks go to the one opened in the worktree.
            if let Some(ahead) = crate::choices::take_ahead(s) {
                s.worktree.carry = s.choices.open.take().map(|(_, c)| c);
                s.ask(Ask::Close { session: ahead });
            }
            s.worktree.note = Some(if made.uncommitted {
                format!(
                    "{} {}",
                    started(&made),
                    pick(
                        "Klasördeki commit'lenmemiş değişiklikler bu çalışma ağacında yok.",
                        "The folder's uncommitted changes are not in this worktree."
                    )
                )
            } else {
                started(&made)
            });
            s.cwd = made.dir.to_string_lossy().into_owned();
            s.ask(Ask::New { cwd: s.cwd.clone() });
        }
        Err(why) => {
            s.worktree.skip = true;
            if !why.contains("git repository") && !why.contains("commit to start from") {
                s.worktree.note = Some(format!(
                    "{} {why}",
                    pick(
                        "Bu sohbet klasörün kendisinde çalışıyor:",
                        "This chat works in the folder itself:"
                    )
                ));
            }
            s.opening = false;
            if let Some(text) = s.queued.take() {
                s.send(text);
            }
        }
    }
}

fn started(made: &Made) -> String {
    format!(
        "{} {} ({} → {}).",
        pick(
            "Bu sohbet kendi çalışma ağacında çalışıyor:",
            "This chat works in a worktree of its own:"
        ),
        made.root.display(),
        made.branch,
        made.base
    )
}

/// A new chat's session opened: the picks made on the session opened ahead are set on it, before its first
/// message goes, which waits for them.
pub fn opened(s: &mut Host, session: &str) {
    let Some(carry) = s.worktree.carry.take() else {
        return;
    };
    let Some(now) = crate::choices::current_mut(s, session).map(|c| c.clone()) else {
        return;
    };
    let pairs = [
        (carry.mode, now.mode),
        (carry.model, now.model),
        (carry.thinking, now.thinking),
    ];
    for (wanted, now) in pairs {
        let (Some(wanted), Some(now)) = (wanted, now) else {
            continue;
        };
        if wanted.current == now.current || !now.options.iter().any(|(v, _)| *v == wanted.current) {
            continue;
        }
        if let Some(c) = crate::choices::current_mut(s, session) {
            let slot = match now.id.as_str() {
                "mode" => c.mode.as_mut(),
                "model" => c.model.as_mut(),
                _ => c.thinking.as_mut(),
            };
            if let Some(slot) = slot {
                slot.current = wanted.current.clone();
            }
        }
        crate::choices::set(s, session, &now.id, &wanted.current, &now.current);
    }
}

/// The folder to open a stored chat in: a worktree removed since the chat ran there leaves its project's folder,
/// where the chat goes on.
pub fn usable(cwd: &str) -> String {
    if inside(cwd) && !std::path::Path::new(cwd).exists() {
        codezal_worktree::in_project(cwd)
    } else {
        cwd.to_owned()
    }
}

/// The folder a stored chat in `cwd` opens in, as [`usable`] says; one moved out of its removed worktree says so
/// in the chat, since what it does now lands in the project's own folder.
pub fn reopen(s: &mut Host, cwd: &str) -> String {
    let to = usable(cwd);
    if to != cwd {
        s.worktree.note = Some(
            pick(
                "Bu sohbetin çalışma ağacı kaldırılmış; sohbet proje klasörünün kendisinde sürüyor.",
                "This chat's worktree was removed; the chat goes on in the project's folder itself.",
            )
            .to_owned(),
        );
    }
    to
}

/// The window leaves the chat shown for another or a new one: a worktree that changed nothing is removed, unless
/// its turn still runs; a new chat starts in the project's folder, not in the worktree of the chat before.
pub fn leave(s: &mut Host) {
    s.worktree.chat += 1;
    s.worktree.skip = false;
    s.worktree.carry = None;
    s.worktree.note = None;
    s.worktree.here = None;
    s.worktree.read_for = None;
    s.worktree.reading = None;
    if let Some((_, job)) = s.worktree.making.take() {
        // Made for a chat left before it came: it is let go of once it is there.
        std::thread::spawn(move || {
            loop {
                if let Some(result) = job.take() {
                    if let Ok(m) = result {
                        codezal_worktree::tidy(&m.dir);
                    }
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
    }
    if inside(&s.cwd) {
        let dir = std::path::PathBuf::from(&s.cwd);
        if !s.live {
            std::thread::spawn(move || codezal_worktree::tidy(&dir));
        }
        s.cwd = codezal_worktree::project_of(&s.cwd).to_owned();
    }
}

/// A turn ended in chat `session`: its worktree is read again when it is the one shown.
pub fn turn_ended(s: &mut Host, session: &str) {
    if s.session.as_deref() == Some(session) {
        s.worktree.stale = true;
    }
}

/// What came in since the last frame; true when the screen has something new to show.
pub fn poll(s: &mut Host, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some((chat, job)) = &s.worktree.making
        && let Some(result) = job.take()
    {
        let chat = *chat;
        s.worktree.making = None;
        if chat == s.worktree.chat {
            made(s, result);
        } else if let Ok(m) = result {
            std::thread::spawn(move || codezal_worktree::tidy(&m.dir));
        }
        changed = true;
    }
    // Once the chat's history is in, so the line comes after it.
    if s.session.is_some()
        && !s.opening
        && !s.fold.transcript.messages.is_empty()
        && let Some(note) = s.worktree.note.take()
    {
        s.fold.marker(NoticeKind::Text(note));
        changed = true;
    }
    changed |= read(s);
    changed |= finished(s, tx);
    changed
}

/// Reads where the open chat's worktree stands, off the window's thread, when it changed folder or ran a turn.
fn read(s: &mut Host) -> bool {
    let mut changed = false;
    if let Some((cwd, job)) = &s.worktree.reading
        && let Some(st) = job.take()
    {
        if *cwd == s.cwd {
            s.worktree.here = st.map(|st| (cwd.clone(), st));
        }
        s.worktree.reading = None;
        changed = true;
    }
    let shown = s.session.is_some() && inside(&s.cwd);
    if !shown {
        s.worktree.here = None;
        return changed;
    }
    let read_for = s.worktree.read_for.as_deref();
    let reading = s.worktree.reading.as_ref().map(|(c, _)| c.as_str());
    if reading.is_none() && (s.worktree.stale || read_for != Some(s.cwd.as_str())) && !s.live {
        s.worktree.stale = false;
        let dir = std::path::PathBuf::from(&s.cwd);
        let job = Pending::spawn(s.waker.as_ref(), move || codezal_worktree::state(&dir));
        s.worktree.reading = Some((s.cwd.clone(), job));
        s.worktree.read_for = Some(s.cwd.clone());
    }
    changed
}

/// The composer's chip naming the open chat's worktree branch, with what it holds; its menu finishes it.
pub fn chip(s: &Host, p: &Pal) -> Option<El> {
    let (_, st) = s.worktree.here.as_ref()?;
    let mut label = st.info.branch.clone();
    if st.ahead > 0 || !st.uncommitted.is_empty() {
        label = format!("{label} · {}", summary(st));
    }
    Some(
        row()
            .key("composer-worktree")
            .h(28.0)
            .px(8.0)
            .gap(6.0)
            .radius(7.0)
            .center_y()
            .hover(p.hover)
            .child(icon(&icons::BRANCH, 14.0).color(p.muted))
            .child(
                text(label)
                    .font(crate::settings::view::style(13.0, 400.0))
                    .color(p.muted)
                    .truncate()
                    .max_w(240.0)
                    .min_w(0.0),
            )
            .child(icon(&icons::CHEVRON_DOWN, 12.0).color(p.faint))
            .on_press_tx(menu),
    )
}

fn summary(st: &codezal_worktree::State) -> String {
    let mut parts = Vec::new();
    if st.ahead > 0 {
        parts.push(format!("{} commit", st.ahead));
    }
    if !st.uncommitted.is_empty() {
        parts.push(format!(
            "{} {}",
            st.uncommitted.len(),
            pick("dosya commit'lenmemiş", "files uncommitted")
        ));
    }
    parts.join(", ")
}

#[derive(Clone, Copy)]
enum Finish {
    Merge,
    Keep,
    Discard,
}

fn menu(s: &mut Host, tx: &mut Tx) {
    let Some((_, st)) = s.worktree.here.as_ref() else {
        return;
    };
    let busy = s.live || s.worktree.finishing.is_some();
    let uncommitted = !st.uncommitted.is_empty();
    let mut m = PopupMenu::new()
        .item(PopupItem::new("about", st.info.root.display().to_string()).enabled(false))
        .separator()
        .item(
            PopupItem::new(
                "merge",
                format!("{} {}", pick("Birleştir:", "Merge into"), st.info.base),
            )
            .enabled(!busy && !uncommitted),
        );
    if uncommitted {
        m = m.item(
            PopupItem::new(
                "commit",
                pick(
                    "Ajandan değişiklikleri commit'lemesini iste",
                    "Ask the agent to commit its changes",
                ),
            )
            .enabled(!busy),
        );
    }
    m = m
        .item(
            PopupItem::new(
                "keep",
                pick(
                    "Dalı tut, klasörü kaldır",
                    "Keep the branch, remove the folder",
                ),
            )
            .enabled(!busy && !uncommitted),
        )
        .item(PopupItem::new("discard", pick("At…", "Throw away…")).enabled(!busy));
    tx.popup_menu(
        m,
        PopupAnchor::Key("composer-worktree".into()),
        |s: &mut Host, picked, tx: &mut Tx| match picked {
            Some("merge") => finish(s, Finish::Merge),
            Some("keep") => finish(s, Finish::Keep),
            Some("commit") => s.send(
                pick(
                    "Bu klasördeki tüm değişiklikleri, işin ne olduğunu anlatan bir mesajla commit'le. Birleştirme, \
                     rebase ya da push yapma.",
                    "Commit all the changes in this folder with a message that says what the work was. Do not \
                     merge, rebase or push.",
                )
                .to_owned(),
            ),
            Some("discard") => confirm_discard(tx),
            _ => {}
        },
    );
}

fn confirm_discard(tx: &mut Tx) {
    let m = PopupMenu::new()
        .item(
            PopupItem::new(
                "about",
                pick(
                    "Dal ve birleştirilmemiş tüm iş silinir.",
                    "The branch and all work not merged are deleted.",
                ),
            )
            .enabled(false),
        )
        .item(PopupItem::new(
            "yes",
            pick("Çalışma ağacını at", "Throw the worktree away"),
        ));
    tx.popup_menu(
        m,
        PopupAnchor::Key("composer-worktree".into()),
        |s: &mut Host, picked, _tx: &mut Tx| {
            if picked == Some("yes") {
                finish(s, Finish::Discard);
            }
        },
    );
}

fn finish(s: &mut Host, how: Finish) {
    let (Some(session), Some((_, st))) = (s.session.clone(), s.worktree.here.as_ref()) else {
        return;
    };
    if s.worktree.finishing.is_some() {
        return;
    }
    let dir = std::path::PathBuf::from(&s.cwd);
    let project = st.info.project.to_string_lossy().into_owned();
    let job = Pending::spawn(s.waker.as_ref(), move || match how {
        Finish::Merge => codezal_worktree::merge(&dir).map(|n| {
            if n == 0 {
                pick(
                    "Geri getirilecek iş yoktu; çalışma ağacı kaldırıldı.",
                    "There was no work to bring back; the worktree is removed.",
                )
                .to_owned()
            } else {
                format!(
                    "{n} {}",
                    pick(
                        "commit birleştirildi; çalışma ağacı kaldırıldı.",
                        "commits merged; the worktree is removed."
                    )
                )
            }
        }),
        Finish::Keep => codezal_worktree::set_aside(&dir).map(|branch| {
            format!(
                "{} {branch}",
                pick(
                    "Çalışma ağacı kaldırıldı; iş şu dalda duruyor:",
                    "The worktree is removed; the work stays on branch"
                )
            )
        }),
        Finish::Discard => codezal_worktree::discard(&dir)
            .map(|()| {
                pick(
                    "Çalışma ağacı ve dalı atıldı.",
                    "The worktree and its branch are thrown away.",
                )
                .to_owned()
            })
            .map_err(Refused::Failed),
    });
    s.worktree.finishing = Some(Finishing {
        session,
        project,
        job,
    });
}

/// A merge, keep or throw-away came back. Done, the chat goes on in the project's folder, its session opened again
/// there since the folder it was in is gone; refused, the chat says why and how to go on.
fn finished(s: &mut Host, tx: &mut Tx) -> bool {
    let Some(result) = s.worktree.finishing.as_ref().and_then(|f| f.job.take()) else {
        return false;
    };
    let Some(Finishing {
        session, project, ..
    }) = s.worktree.finishing.take()
    else {
        return false;
    };
    let shown = s.session.as_deref() == Some(session.as_str());
    let line = match &result {
        Ok(done) => done.clone(),
        Err(Refused::Uncommitted(files)) => format!(
            "{} {}",
            files.len(),
            pick(
                "dosya henüz commit'lenmedi; önce ajandan commit'lemesini iste.",
                "files are not committed yet; ask the agent to commit them first."
            )
        ),
        Err(Refused::Conflict(_)) => pick(
            "İş, tabanın o zamandan beri aldığı değişikliklerle çakışıyor. Ajandan tabanın üzerine rebase edip \
             çakışmaları çözmesini iste, sonra yeniden birleştir.",
            "The work conflicts with what its base got since. Ask the agent to rebase onto the base and resolve \
             the conflicts, then merge again.",
        )
        .to_owned(),
        Err(why) => why.to_string(),
    };
    if result.is_ok() {
        s.worktree.here = None;
        if shown {
            // Opened again, its history is replayed; the line is said once that is in.
            s.open_session(&session, &project);
            s.worktree.note = Some(line);
        }
    } else {
        if shown {
            s.fold.marker(NoticeKind::Text(line));
        }
        s.worktree.stale = true;
    }
    tx.instant();
    true
}

/// The settings' line for whether new chats get a worktree.
pub fn setting_line(s: &Host, p: &Pal) -> El {
    crate::settings::view::line(
        p,
        "worktrees",
        pick("Çalışma ağacı", "Worktree"),
        Some(pick(
            "Git deposundaki yeni bir sohbet kendi dalında, ayrı bir klasörde çalışır; iş bitince birleştirilir. \
             Masaüstü, TUI ve komut satırı bu ayarı paylaşır.",
            "A new chat in a git repository works on a branch of its own in a folder of its own, merged when the \
             work is done. The desktop app, the TUI and the command line share this setting.",
        )),
        crate::settings::view::choice(p, "choose-worktrees", setting_name(s.worktree.setting))
            .on_press_tx(pick_setting),
    )
}

fn setting_name(u: Use) -> &'static str {
    match u {
        Use::Always => pick("Her zaman", "Always"),
        Use::Ask => pick("Sor", "Ask"),
        Use::Never => pick("Asla", "Never"),
    }
}

fn pick_setting(s: &mut Host, tx: &mut Tx) {
    let mut m = PopupMenu::new();
    for u in Use::ALL {
        m = m.item(PopupItem::new(u.as_str(), setting_name(u)).checked(s.worktree.setting == u));
    }
    tx.popup_menu(
        m,
        PopupAnchor::Key("choose-worktrees".into()),
        |s: &mut Host, picked, tx: &mut Tx| {
            let Some(u) = picked.and_then(Use::parse) else {
                return;
            };
            let saved = crate::sidebar::saved::home()
                .ok_or_else(|| "no home folder".to_owned())
                .and_then(|h| u.save(&h).map_err(|e| e.to_string()));
            match saved {
                Ok(()) => s.worktree.setting = u,
                Err(e) => eprintln!("codezal-desktop: could not keep the worktree setting: {e}"),
            }
            tx.instant();
        },
    );
}

/// The home screen's box for a worktree, when each new chat is asked: beside the project it will work in.
pub fn home_box(s: &Host, p: &Pal) -> Option<El> {
    if s.worktree.setting != Use::Ask || s.cwd.is_empty() {
        return None;
    }
    let on = s.worktree.ticked;
    let mut square = el()
        .size(15.0, 15.0)
        .radius(4.0)
        .center()
        .border(1.0, if on { p.text } else { p.faint });
    if on {
        square = square
            .fill(p.text)
            .child(icon(&icons::CHECK, 11.0).color(p.bg_base));
    }
    Some(
        row()
            .key("worktree-box")
            .h(30.0)
            .px(10.0)
            .gap(8.0)
            .radius(8.0)
            .center_y()
            .hover(p.hover)
            .child(square)
            .child(
                text(pick("Çalışma ağacı", "Worktree").to_owned())
                    .font(crate::settings::view::style(13.0, 400.0))
                    .color(p.muted),
            )
            .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                s.worktree.ticked = !s.worktree.ticked;
                tx.instant();
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_repository_folder_outside_a_worktree_is_moved() {
        let mut s = Host::for_test("/p");
        s.worktree.setting = Use::Always;
        assert!(wanted(&s));
        s.cwd = "/p/.codezal/worktrees/abc".into();
        assert!(!wanted(&s));
        s.cwd = String::new();
        assert!(!wanted(&s));
    }

    #[test]
    fn asked_each_time_the_box_decides() {
        let mut s = Host::for_test("/p");
        s.worktree.setting = Use::Ask;
        assert!(!wanted(&s));
        s.worktree.ticked = true;
        assert!(wanted(&s));
        s.worktree.setting = Use::Never;
        assert!(!wanted(&s));
    }

    #[test]
    fn a_new_chat_starts_in_the_project_not_the_worktree_before() {
        let mut s = Host::for_test("/p/.codezal/worktrees/abc/src");
        s.live = true;
        leave(&mut s);
        assert_eq!(s.cwd, "/p");
    }

    #[test]
    fn a_chat_whose_worktree_is_gone_opens_in_its_project() {
        assert_eq!(usable("/nowhere/p/.codezal/worktrees/abc"), "/nowhere/p");
        assert_eq!(
            usable("/nowhere/p/.codezal/worktrees/abc/src"),
            "/nowhere/p/src"
        );
        let mut s = Host::for_test("/nowhere/p");
        assert_eq!(
            reopen(&mut s, "/nowhere/p/.codezal/worktrees/abc"),
            "/nowhere/p"
        );
        assert!(s.worktree.note.is_some());
        assert_eq!(usable("/nowhere/p"), "/nowhere/p");
    }

    #[test]
    fn a_folder_is_read_once_until_a_turn_ends() {
        let mut s = Host::for_test("/nowhere/p/.codezal/worktrees/abc");
        s.session = Some("s1".into());
        read(&mut s);
        assert!(s.worktree.reading.is_some());
        s.worktree.reading = None;
        read(&mut s);
        assert!(
            s.worktree.reading.is_none(),
            "read again with nothing changed"
        );
        turn_ended(&mut s, "s1");
        read(&mut s);
        assert!(s.worktree.reading.is_some());
    }

    #[test]
    fn the_first_message_waits_for_the_worktree() {
        let mut s = Host::for_test("/nowhere-a-repository");
        s.worktree.setting = Use::Always;
        assert!(moving(&mut s, "hi"));
        assert_eq!(s.queued.as_deref(), Some("hi"));
        assert!(s.opening);
        assert!(s.worktree.making.is_some());
    }
}
