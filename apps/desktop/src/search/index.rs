//! What the chats said, for the search to look into: the text of each chat's messages, the person's and the
//! agent's, read from codezal's saved sessions through codezal's own reader. Only read, never written. Tool output
//! and pictures are left out, so a chat is found by what was said in it and the index stays small.

use std::collections::HashMap;

use codezal_providers::{Item, Part};
use codezal_store::Store;

/// One message: its text as written, and folded for matching.
pub struct Said {
    text: String,
    folded: String,
}

/// A chat's messages, and the `updatedAt` they were read at, to read it again only once it changed.
pub struct Chat {
    updated: String,
    said: Vec<Said>,
}

pub type Index = HashMap<String, Chat>;

/// The chats `wanted` (id and `updatedAt`), taking from `old` those that did not change since. Runs on a thread
/// of its own: a long history takes a moment to read.
pub fn build(wanted: Vec<(String, String)>, mut old: Index) -> Index {
    let store = Store::open(&codezal_store::default_home()).ok();
    let mut index = Index::new();
    for (id, updated) in wanted {
        if let Some(chat) = old.remove(&id).filter(|c| c.updated == updated) {
            index.insert(id, chat);
            continue;
        }
        let Some(data) = store.as_ref().and_then(|s| s.load(&id).ok().flatten()) else {
            continue;
        };
        let said = data.items.iter().filter_map(text_of).map(said).collect();
        index.insert(id, Chat { updated, said });
    }
    index
}

fn text_of(item: &Item) -> Option<String> {
    let text = match item {
        Item::User { content, .. } => content
            .iter()
            .filter_map(|p| match p {
                Part::Text { text } => Some(text.as_str()),
                Part::Image { .. } | Part::Document { .. } => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
        Item::Assistant { text } => text.clone(),
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn said(text: String) -> Said {
    Said {
        folded: crate::settings::fold(&text),
        text,
    }
}

/// The first message of `chat` that holds every word of `words` (folded), as a line around where it matches.
pub fn find(chat: &Chat, words: &[String]) -> Option<String> {
    let first = words.first()?;
    let said = chat
        .said
        .iter()
        .find(|s| words.iter().all(|w| s.folded.contains(w.as_str())))?;
    Some(snippet(said, first))
}

/// The chars around the first place `word` is, on one line, cut with an ellipsis where the message goes on.
fn snippet(said: &Said, word: &str) -> String {
    const BEFORE: usize = 30;
    const LEN: usize = 110;
    let chars: Vec<char> = said.text.chars().collect();
    // Folding keeps one char for one char, save for a few rare letters; where it did not, the line starts at the top.
    let at = said
        .folded
        .find(word)
        .and_then(|b| said.folded.get(..b))
        .map(|before| before.chars().count())
        .filter(|_| said.folded.chars().count() == chars.len())
        .unwrap_or(0);
    let start = at.saturating_sub(BEFORE);
    let end = (start + LEN).min(chars.len());
    let mut line: String = chars
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .map(|c| if c.is_whitespace() { ' ' } else { *c })
        .collect();
    line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if start > 0 {
        line.insert(0, '…');
    }
    if end < chars.len() {
        line.push('…');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(texts: &[&str]) -> Chat {
        Chat {
            updated: String::new(),
            said: texts.iter().map(|t| said((*t).to_owned())).collect(),
        }
    }

    fn words(q: &str) -> Vec<String> {
        crate::settings::fold(q)
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn a_chat_is_found_by_a_message_that_holds_every_word() {
        let c = chat(&["merhaba", "Google Drive bağlantısı ÇALIŞMIYOR", "tamam"]);
        assert_eq!(
            find(&c, &words("drive calismiyor")).as_deref(),
            Some("Google Drive bağlantısı ÇALIŞMIYOR")
        );
        assert_eq!(find(&c, &words("drive tamam")), None);
        assert_eq!(find(&c, &[]), None);
    }

    #[test]
    fn a_long_message_shows_the_part_around_the_match_on_one_line() {
        let long = format!(
            "{}\nanahtar kelime burada\n{}",
            "a ".repeat(60),
            "b ".repeat(80)
        );
        let line = find(&chat(&[&long]), &words("kelime")).unwrap();
        assert!(line.starts_with('…') && line.ends_with('…'));
        assert!(line.contains("anahtar kelime burada"));
        assert!(!line.contains('\n'));
    }

    #[test]
    fn tool_output_and_pictures_are_left_out() {
        let user = Item::User {
            content: vec![
                Part::Text {
                    text: "şuna bak".into(),
                },
                Part::Image {
                    mime_type: "image/png".into(),
                    data: "AAAA".into(),
                },
            ],
            checkpoint: None,
        };
        assert_eq!(text_of(&user).as_deref(), Some("şuna bak"));
        let tool = Item::ToolResult {
            call_id: "c".into(),
            output: "secret".into(),
            is_error: false,
            images: vec![],
        };
        assert_eq!(text_of(&tool), None);
    }
}
