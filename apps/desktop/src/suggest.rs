//! The composer's suggestions, as the terminal UI offers them: `/` at the start of a message lists the window's own
//! commands (see [`crate::compose::commands`]), then those the chat's agent announced (`available_commands_update`,
//! Codezal's `/init`, `/review` and its skills, or another agent's own), and an `@` word lists the folder's files. Choosing one puts it in the message: the command's name,
//! or the file's path, which the model reads with its own tools when it needs it.

use std::collections::HashMap;

use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use crate::host::Host;
use crate::words;

/// The rows shown at most.
const SHOWN: usize = 8;
/// The matches kept at most, so a large folder does not hold the composer up.
const KEPT: usize = 50;

/// A command an agent announced for a session.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub name: String,
    pub description: String,
    /// What it takes after its name, when it takes something.
    pub hint: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// The commands each session's agent announced.
    commands: HashMap<String, Vec<Command>>,
    /// The files of a folder, listed when an `@` word was first typed there.
    files: Option<(String, Vec<String>)>,
    /// The listing of a folder on its way from a thread: git or a walk can take a while in a large one.
    listing: Option<(String, crate::panel::work::Pending<Vec<String>>)>,
    /// The row marked.
    at: usize,
    /// The composer's text the list was closed over with Escape; it opens again once the text changes.
    closed: Option<String>,
}

/// One row of the list, and what choosing it writes in place of `start..end`.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub label: String,
    pub detail: String,
    insert: String,
    start: usize,
    end: usize,
}

/// Keeps what an agent announced for `session`.
pub fn announced(s: &mut Host, session: &str, list: &[Value]) {
    let commands = list
        .iter()
        .filter_map(|c| {
            let name = c["name"].as_str()?.trim_start_matches('/').to_owned();
            Some(Command {
                name,
                description: c["description"].as_str().unwrap_or_default().to_owned(),
                hint: c
                    .pointer("/input/hint")
                    .and_then(Value::as_str)
                    .filter(|h| !h.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect();
    s.suggest.commands.insert(session.to_owned(), commands);
}

/// The session a message would go to now: the open chat's, or the one opened ahead for the home screen.
fn session(s: &Host) -> Option<&str> {
    if let Some(id) = s.session.as_deref() {
        return Some(id);
    }
    match &s.choices.ahead {
        crate::choices::Ahead::Ready { session, cwd, .. } if *cwd == s.cwd => Some(session),
        _ => None,
    }
}

/// The rows the composer offers for what is typed now; empty when nothing is to be offered.
pub fn items(s: &Host) -> Vec<Item> {
    let edit = &s.edit;
    if !edit.focused || edit.anchor != edit.focus || s.suggest.closed.as_deref() == Some(&edit.text)
    {
        return Vec::new();
    }
    // The window's own commands first; an agent's of the same name gives way to them.
    let mut commands = crate::compose::commands::listed();
    commands.extend(
        session(s)
            .and_then(|id| s.suggest.commands.get(id))
            .into_iter()
            .flatten()
            .filter(|c| !crate::compose::commands::is_local(&c.name))
            .cloned(),
    );
    let files = match &s.suggest.files {
        Some((cwd, files)) if *cwd == s.cwd => files.as_slice(),
        _ => &[],
    };
    offered(&edit.text, edit.focus, &commands, files)
}

/// What `text` with the caret at `cursor` is offered from `commands` and `files`.
fn offered(text: &str, cursor: usize, commands: &[Command], files: &[String]) -> Vec<Item> {
    if !text.is_char_boundary(cursor) {
        return Vec::new();
    }
    let before = &text[..cursor];
    if let Some(query) = before.strip_prefix('/')
        && !query.contains(char::is_whitespace)
    {
        let end = word_end(text, 0);
        let query = query.to_lowercase();
        let mut scored: Vec<(u32, &Command)> = commands
            .iter()
            .filter_map(|c| Some((score(&query, &c.name.to_lowercase())?, c)))
            .collect();
        scored.sort_by_key(|(s, c)| (*s, c.name.len()));
        return scored
            .into_iter()
            .take(KEPT)
            .map(|(_, c)| Item {
                label: format!("/{}", c.name),
                detail: match &c.hint {
                    Some(h) if c.description.is_empty() => h.clone(),
                    Some(h) => format!("{} · {h}", c.description),
                    None => c.description.clone(),
                },
                insert: format!("/{} ", c.name),
                start: 0,
                end,
            })
            .collect();
    }
    let Some((start, query)) = mention(text, cursor) else {
        return Vec::new();
    };
    let end = word_end(text, start);
    matches(query, files)
        .into_iter()
        .map(|path| Item {
            label: path.clone(),
            detail: String::new(),
            insert: insertion(&path),
            start,
            end,
        })
        .collect()
}

/// The `@` word the caret is in or at the end of: where its `@` is, and what follows it up to the caret. The `@`
/// starts the message or follows a space, so an address such as `me@example.com` is not one.
fn mention(text: &str, cursor: usize) -> Option<(usize, &str)> {
    let before = &text[..cursor];
    let start = before.rfind(char::is_whitespace).map_or(0, |i| {
        i + before[i..].chars().next().map_or(1, char::len_utf8)
    });
    let query = before[start..].strip_prefix('@')?;
    (!query.starts_with('"')).then_some((start, query))
}

/// Where the word at `start` ends: at the next space or the end of the text.
fn word_end(text: &str, start: usize) -> usize {
    text[start..]
        .find(char::is_whitespace)
        .map_or(text.len(), |i| start + i)
}

/// How well `query` matches `name`, lower first; none when its letters are not all there in order. The whole
/// name typed out comes first, then a name it begins, one it is in, and one its letters are spread over.
fn score(query: &str, name: &str) -> Option<u32> {
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if let Some(at) = name.find(query) {
        return Some(100 + at as u32);
    }
    let mut gaps = 0;
    let mut rest = name.chars();
    for q in query.chars() {
        let mut skipped = 0;
        loop {
            let c = rest.next()?;
            if c == q {
                break;
            }
            skipped += 1;
        }
        gaps += skipped;
    }
    Some(1000 + gaps)
}

/// The paths that match `query`, best first: a match in the file's own name before one in the folders above it,
/// then the shallower and shorter path. With nothing typed, the top of the tree.
fn matches(query: &str, files: &[String]) -> Vec<String> {
    let query = query.to_lowercase();
    let mut scored: Vec<(u32, usize, usize, &String)> = files
        .iter()
        .filter_map(|path| {
            let lower = path.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or_default();
            let s = if query.is_empty() {
                0
            } else {
                let in_name = (!query.contains('/'))
                    .then(|| score(&query, name))
                    .flatten();
                let in_path = score(&query, &lower).map(|s| s + 10_000);
                in_name.into_iter().chain(in_path).min()?
            };
            Some((s, path.matches('/').count(), path.len(), path))
        })
        .collect();
    scored.sort();
    scored
        .into_iter()
        .take(KEPT)
        .map(|(.., p)| p.clone())
        .collect()
}

/// What goes in the message for `path`: `@path`, in quotes when it holds a space, and a space after it.
fn insertion(path: &str) -> String {
    if path.contains(char::is_whitespace) {
        format!("@\"{path}\" ")
    } else {
        format!("@{path} ")
    }
}

/// The composer's text changed: the first row is marked again, and an `@` word lists the folder's files once.
pub fn changed(s: &mut Host) {
    s.suggest.at = 0;
    if s.suggest.closed.as_deref() != Some(&s.edit.text) {
        s.suggest.closed = None;
    }
    let typing_mention =
        s.edit.text.is_char_boundary(s.edit.focus) && mention(&s.edit.text, s.edit.focus).is_some();
    let here = |c: &String| *c == s.cwd;
    let listed = s.suggest.files.as_ref().is_some_and(|(c, _)| here(c))
        || s.suggest.listing.as_ref().is_some_and(|(c, _)| here(c));
    if typing_mention && !listed {
        let cwd = s.cwd.clone();
        let dir = cwd.clone();
        let pending = crate::panel::work::Pending::spawn(s.waker.as_ref(), move || {
            crate::panel::files::paths(&dir)
        });
        s.suggest.listing = Some((cwd, pending));
    } else if !typing_mention && listed {
        // Listed again at the next `@`, so files made since are there.
        s.suggest.files = None;
        s.suggest.listing = None;
    }
}

/// Takes the folder's files once they are listed; true when they came.
pub fn tick(s: &mut Host) -> bool {
    let Some((cwd, pending)) = &s.suggest.listing else {
        return false;
    };
    let Some(files) = pending.take() else {
        return false;
    };
    s.suggest.files = Some((cwd.clone(), files));
    s.suggest.listing = None;
    true
}

/// The composer's keys while the list shows: the arrows move the mark, Return and Tab choose, Escape closes.
pub fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let list = items(s);
    if list.is_empty() || ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }
    let n = list.len();
    match ev.key {
        Key::Down => s.suggest.at = (s.suggest.at + 1) % n,
        Key::Up => s.suggest.at = (s.suggest.at + n - 1) % n,
        Key::Enter | Key::Tab if !ev.mods.shift => {
            let Some(item) = list.get(s.suggest.at.min(n - 1)) else {
                return false;
            };
            // Return on a name typed out in full sends the message rather than only adding a space after it.
            if ev.key == Key::Enter && typed_out(&s.edit.text, item) {
                return false;
            }
            let item = item.clone();
            choose(s, &item, tx);
        }
        Key::Escape => s.suggest.closed = Some(s.edit.text.clone()),
        _ => return false,
    }
    tx.instant();
    true
}

/// Whether `text` already holds what choosing `item` would write, but for the space after it.
fn typed_out(text: &str, item: &Item) -> bool {
    text.get(item.start..item.end) == Some(item.insert.trim_end())
}

fn choose(s: &mut Host, item: &Item, tx: &mut Tx) {
    // One of the window's own commands acts at once, in place of the word that named it.
    if let Some(name) = item.label.strip_prefix('/')
        && item.start == 0
        && crate::compose::commands::is_local(name)
    {
        let text = &s.edit.text;
        let rest = text
            .get(item.end.min(text.len())..)
            .unwrap_or("")
            .trim_start()
            .to_owned();
        s.edit.replace_text(rest);
        s.edit.set_caret(0);
        s.suggest.at = 0;
        crate::compose::commands::run(s, name, tx);
        return;
    }
    let text = &s.edit.text;
    let (start, end) = (item.start.min(text.len()), item.end.min(text.len()));
    let new = format!("{}{}{}", &text[..start], item.insert, &text[end..]);
    s.edit.replace_text(new);
    s.edit.set_caret(start + item.insert.len());
    s.edit.focused = true;
    s.suggest.at = 0;
    s.suggest.files = None;
    s.suggest.listing = None;
}

/// The row the screen reader is told is marked.
pub fn active(s: &Host) -> Option<String> {
    let list = items(s);
    (!list.is_empty()).then(|| format!("suggest-{}", s.suggest.at.min(list.len() - 1)))
}

/// The list over the composer while there is something to offer.
pub fn overlay(s: &Host, p: &Pal) -> Vec<El> {
    let list = items(s);
    if list.is_empty() {
        return Vec::new();
    }
    let at = s.suggest.at.min(list.len() - 1);
    // The rows around the mark, so moving down a long list keeps it in view.
    let first = at.saturating_sub(SHOWN - 1);
    let rows = list
        .iter()
        .enumerate()
        .skip(first)
        .take(SHOWN)
        .map(|(i, item)| {
            let item_c = item.clone();
            row()
                .key(format!("suggest-{i}"))
                .w_full()
                .h(30.0)
                .px(10.0)
                .gap(10.0)
                .radius(7.0)
                .center_y()
                .fill(if i == at {
                    p.hover
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover(p.hover)
                .child(
                    text(item.label.clone())
                        .font(crate::settings::view::style(13.0, 500.0))
                        .color(p.text)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    text(item.detail.clone())
                        .font(crate::settings::view::style(12.5, 400.0))
                        .color(p.faint)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .on_press_tx(move |s: &mut Host, tx: &mut Tx| {
                    choose(s, &item_c, tx);
                    tx.instant();
                })
        });
    let heading = if list.first().is_some_and(|c| c.label.starts_with('/')) {
        words::commands()
    } else {
        words::files()
    };
    vec![
        col()
            .key("suggest")
            .w(560.0)
            .padding(6.0)
            .gap(1.0)
            .radius(12.0)
            .fill(p.layer2)
            .border(1.0, p.border)
            .shadow(4.0, 18.0, p.shadow)
            .child(
                text(heading.to_owned())
                    .font(crate::settings::view::style(12.0, 400.0))
                    .color(p.faint)
                    .px(10.0)
                    .py(5.0),
            )
            .children(rows)
            .child(el().h(0.0))
            // The list shows only while the composer has focus. A press that took it away would close the list
            // on the way down, and the row would be gone before the release that chooses it.
            .preserve_focus_on_press(true)
            .above("composer", 8.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands() -> Vec<Command> {
        ["init", "review", "skill:pdf"]
            .iter()
            .map(|n| Command {
                name: (*n).into(),
                description: format!("{n} it"),
                hint: (*n == "review").then(|| "target".into()),
            })
            .collect()
    }

    #[test]
    fn a_slash_at_the_start_lists_the_commands_that_match() {
        let c = commands();
        let all = offered("/", 1, &c, &[]);
        assert_eq!(all.len(), 3);
        let got = offered("/rev", 4, &c, &[]);
        assert_eq!(got[0].label, "/review");
        assert_eq!(got[0].detail, "review it · target");
        assert!(
            offered("/review now", 11, &c, &[]).is_empty(),
            "past the name"
        );
        assert!(
            offered("say /re", 7, &c, &[]).is_empty(),
            "only at the start"
        );
    }

    #[test]
    fn choosing_a_command_writes_its_name_and_a_space() {
        let mut s = Host::for_test("/p");
        s.suggest
            .commands
            .insert(crate::host::DRAFT.into(), commands());
        s.session = Some(crate::host::DRAFT.into());
        s.edit = rune::TextEdit::new("/ini");
        s.edit.set_caret(4);
        s.edit.focused = true;
        let list = items(&s);
        choose(&mut s, &list[0], &mut Tx::default());
        assert_eq!(s.edit.text, "/init ");
    }

    #[test]
    fn an_at_word_lists_files_by_their_name_first() {
        let files = vec![
            "src/main.rs".to_owned(),
            "docs/maintenance.md".to_owned(),
            "README.md".to_owned(),
        ];
        let got = offered("look at @main", 13, &[], &files);
        assert_eq!(got[0].label, "src/main.rs");
        assert_eq!((got[0].start, got[0].end), (8, 13));
        assert_eq!(got[0].insert, "@src/main.rs ");
        assert!(
            offered("me@main", 7, &[], &files).is_empty(),
            "an address is not one"
        );
    }

    #[test]
    fn return_on_a_name_typed_out_in_full_is_left_to_send_the_message() {
        let c = commands();
        let full = offered("/init", 5, &c, &[]);
        assert!(typed_out("/init", &full[0]));
        let part = offered("/in", 3, &c, &[]);
        assert!(!typed_out("/in", &part[0]));
    }

    #[test]
    fn escape_closes_the_list_until_the_text_changes() {
        let mut s = Host::for_test("/p");
        s.suggest
            .commands
            .insert(crate::host::DRAFT.into(), commands());
        s.session = Some(crate::host::DRAFT.into());
        s.edit = rune::TextEdit::new("/");
        s.edit.set_caret(1);
        s.edit.focused = true;
        assert!(!items(&s).is_empty());
        s.suggest.closed = Some("/".into());
        assert!(items(&s).is_empty());
        s.edit = rune::TextEdit::new("/i");
        s.edit.set_caret(2);
        s.edit.focused = true;
        changed(&mut s);
        assert!(!items(&s).is_empty());
    }
}
