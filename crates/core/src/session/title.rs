//! A session's title written by the model: after the first turn that answered, the session's model gets the first
//! message and the answer and writes a few words for the session list, in place of the message's first line,
//! which often starts in the middle of a thought or with a pasted log.
//!
//! It is one more model call per session, so `autoTitle: false` in the config turns it off. It runs after the turn,
//! beside whatever comes next. A title the person gave meanwhile stays, and so does the first line when the call
//! fails or gives nothing usable.

use std::sync::Arc;

use codezal_protocol::SessionUpdate;
use codezal_providers::{Item, ModelRequest, Part};
use codezal_store::Record;

use super::compaction::collect_text;
use super::Session;
use crate::{Client, Engine};

/// Most of the message and of the answer sent, in characters: enough for the topic, cheap to send.
const MOST_INPUT_CHARS: usize = 1500;
/// Most output the call may take: a title is a few tokens, but a model that reasons spends some first.
const MOST_TOKENS: u32 = 1024;
/// Longest title kept, in characters, as for one taken from the message.
const MOST_TITLE_CHARS: usize = 80;
/// The longest the call may take: a few words come in seconds, and a provider that hangs must not keep the session.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

const SYSTEM: &str = "You name chats for a list. You get the user's first message and the assistant's answer. \
Write a title of 3 to 6 words in the language of the user's message, in sentence case (capitals only where the \
language needs them), with typos fixed. Name the topic as a short noun phrase, such as \"Windows build fix\" or \
\"Cold room load calculation\"; do not repeat the message or ask a question. Answer with the title alone: no \
quotes, no full stop, no emoji, no label.";

/// The start of `text` up to `most` characters.
fn start_of(text: &str, most: usize) -> &str {
    match text.char_indices().nth(most) {
        Some((at, _)) => text.get(..at).unwrap_or(text),
        None => text,
    }
}

/// What the model gets: the first message and the answer, each cut short.
fn request_text(message: &str, answer: &str) -> String {
    let mut out = format!(
        "The user's first message:\n{}",
        start_of(message.trim(), MOST_INPUT_CHARS)
    );
    if !answer.trim().is_empty() {
        out.push_str(&format!(
            "\n\nThe assistant's answer (cut short):\n{}",
            start_of(answer.trim(), MOST_INPUT_CHARS)
        ));
    }
    out
}

/// The title in the model's answer: its first line without the quotes, marks and labels models add anyway;
/// `None` when nothing is left.
fn cleaned(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = line
        .trim_start_matches('#')
        .trim()
        .strip_prefix("Title:")
        .unwrap_or(line.trim_start_matches('#').trim())
        .trim();
    let line = line
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '*' | '“' | '”' | '«' | '»'))
        .trim()
        .trim_end_matches('.')
        .trim();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return None;
    }
    let mut title: String = line.chars().take(MOST_TITLE_CHARS).collect();
    if line.chars().count() > MOST_TITLE_CHARS {
        title.push('…');
    }
    Some(title)
}

/// The text of the first user message among `items`.
fn first_message(items: &[Item]) -> Option<String> {
    items.iter().find_map(|i| match i {
        Item::User { content, .. } => content.iter().find_map(|p| match p {
            Part::Text { text } if !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        }),
        _ => None,
    })
}

impl Session {
    /// Has the session's model title the session, which got `derived` from its first message this turn. Gives up
    /// quietly: the derived title is a fine one to keep.
    pub(super) async fn title_by_model(
        self: Arc<Self>,
        eng: Arc<Engine>,
        client: Arc<dyn Client>,
        derived: String,
    ) {
        let (items, model_override, effort) = {
            let st = self.state.lock().await;
            (
                st.items.clone(),
                st.model.clone(),
                st.thinking.clone().or_else(|| eng.config.thinking.clone()),
            )
        };
        let Some(message) = first_message(&items) else {
            return;
        };
        let answer = crate::subagent::final_answer(&items);
        let Ok((provider, model)) = eng.resolve(model_override.as_deref()) else {
            return;
        };
        let req = ModelRequest {
            model: model.clone(),
            system: SYSTEM.into(),
            items: vec![Item::user_text(request_text(&message, &answer))],
            tools: Vec::new(),
            max_tokens: eng.config.max_output_tokens.min(MOST_TOKENS),
            cache_key: None,
            // A title needs little thought; where the session reasons at a level, it is asked at the lowest.
            effort: effort.map(|_| "low".to_string()),
            cache_hour: false,
        };
        // Given up when the session closes meanwhile, so nothing is written for a session that is gone.
        let closing = self.wake.closing();
        let answer = tokio::select! {
            a = tokio::time::timeout(TIMEOUT, collect_text(provider.as_ref(), &req)) => a,
            _ = closing.cancelled() => return,
        };
        let Ok(Ok((text, _, tokens))) = answer else {
            return;
        };
        let provider_id = eng.provider_id(model_override.as_deref());
        self.charge(&eng, provider_id.as_deref(), &model, tokens)
            .await;
        let Some(title) = cleaned(&text) else {
            return;
        };
        if eng.session(&self.id).is_none() {
            return;
        }
        {
            let mut st = self.state.lock().await;
            // Renamed meanwhile: the person's title stays.
            if st.title.as_deref() != Some(derived.as_str()) {
                return;
            }
            st.title = Some(title.clone());
        }
        if let Err(e) = eng.store.append(
            &self.id,
            &[Record::Title {
                title: title.clone(),
            }],
        ) {
            tracing::error!("session {}: cannot write title: {e:#}", self.id);
        }
        self.notify(
            &client,
            SessionUpdate::SessionInfoUpdate {
                title: Some(title),
                updated_at: Some(chrono::Utc::now().to_rfc3339()),
                meta: None,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_loses_what_models_add() {
        assert_eq!(
            cleaned("Windows build fix").as_deref(),
            Some("Windows build fix")
        );
        assert_eq!(
            cleaned("\n\"Soğuk oda hesabı.\"\nmore").as_deref(),
            Some("Soğuk oda hesabı")
        );
        assert_eq!(
            cleaned("Title: **Cache warmup**").as_deref(),
            Some("Cache warmup")
        );
        assert_eq!(
            cleaned("# Release   notes").as_deref(),
            Some("Release notes")
        );
        assert_eq!(cleaned("  \n\"\"\n"), None);
        let long = cleaned(&"word ".repeat(40)).unwrap();
        assert_eq!(long.chars().count(), MOST_TITLE_CHARS + 1);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn the_request_is_cut_short() {
        let t = request_text(&"ç".repeat(2000), "");
        assert_eq!(t.matches('ç').count(), MOST_INPUT_CHARS);
        assert!(!t.contains("answer"));
        assert!(request_text("fix it", "Done.").contains("answer (cut short):\nDone."));
    }
}
