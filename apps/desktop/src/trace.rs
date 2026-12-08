//! A turn's numbers under its reply, for looking into a slow or costly one: how long the first output took after
//! the message went, how many tools it called, and the tokens the agent counted for it. Off unless turned on under
//! Settings › Diagnostics, since most turns need none of it. A tokens-per-second figure is left out: a reply here
//! spans the turn's tool runs, so any rate would count their time as the model's.

use opencode_kit::model::{Message, Part, user_created};
use rune::{El, text};
use session_view::palette::Pal;
use session_view::timeline::MessageFooterInfo;

use crate::fold::Fold;
use crate::host::Host;
use crate::words;

/// What the line says about the turn whose first reply is `message`; none when it knows nothing of it.
pub fn line_for(fold: &Fold, message: &str) -> Option<String> {
    let messages = &fold.transcript.messages;
    let at = messages
        .iter()
        .position(|m| matches!(m, Message::Assistant(a) if a.id == message))?;
    let (from, said) = messages
        .get(..at)?
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, m)| match m {
            Message::User { id, .. } => Some((i, id.as_str())),
            _ => None,
        })?;
    let end = messages
        .get(at..)?
        .iter()
        .position(|m| matches!(m, Message::User { .. }))
        .map_or(messages.len(), |n| at + n);
    let turn = messages.get(from + 1..end)?;
    let mut parts = Vec::new();
    let first = turn.iter().find_map(|m| match m {
        Message::Assistant(a) if a.created > 0 => Some(a.created),
        _ => None,
    });
    if let (Some(sent), Some(first)) = (user_created(said), first) {
        parts.push(words::first_output_after((first - sent).max(0)));
    }
    let calls = turn
        .iter()
        .filter_map(|m| match m {
            Message::Assistant(a) => Some(a),
            _ => None,
        })
        .flat_map(|a| &a.parts)
        .filter(|p| matches!(p, Part::Tool { .. }))
        .count();
    if calls > 0 {
        parts.push(words::tool_calls(calls));
    }
    // A provider that reports no usage leaves the agent's count at nothing, which says nothing.
    if let Some(u) = fold.usage.get(said).filter(|u| u.total_tokens > 0) {
        parts.push(words::tokens_used(
            u.input_tokens,
            u.output_tokens,
            u.cached_read_tokens.unwrap_or(0),
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

pub fn footer(s: &Host, p: &Pal, info: &MessageFooterInfo<'_>) -> Vec<El> {
    if !s.settings.prefs.details || !info.completed || info.session_id != s.fold.transcript.session
    {
        return Vec::new();
    }
    line_for(&s.fold, info.message_id)
        .map(|t| {
            text(t)
                .key("trace")
                .font(crate::settings::view::style(12.0, 400.0))
                .color(p.faint)
                .pt(4.0)
        })
        .into_iter()
        .collect()
}

/// Moves when a turn's numbers do, or the line is turned on or off, so a finished turn's footer is drawn again.
pub fn version(s: &Host) -> u64 {
    if s.settings.prefs.details {
        1 + s.fold.usage.len() as u64
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_tells_its_first_output_calls_and_tokens() {
        let mut f = Fold::new("s1");
        let said = f.user("hi", 1000);
        let update: codezal_protocol::SessionUpdate = serde_json::from_value(serde_json::json!(
            {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Done."}}
        ))
        .unwrap();
        f.apply(&update, 3500);
        f.used(Some(codezal_protocol::Usage {
            input_tokens: 1200,
            output_tokens: 34,
            total_tokens: 1234,
            cached_read_tokens: Some(1000),
            cached_write_tokens: None,
        }));
        f.end(crate::fold::Ended::Done, 4000);
        let reply = f
            .transcript
            .messages
            .iter()
            .find_map(|m| match m {
                Message::Assistant(a) => Some(a.id.clone()),
                _ => None,
            })
            .unwrap();
        let line = line_for(&f, &reply).expect("a line");
        assert_eq!(
            line,
            format!(
                "{} · {}",
                words::first_output_after(2500),
                words::tokens_used(1200, 34, 1000)
            )
        );
        assert!(f.usage.contains_key(&said));
        assert_eq!(line_for(&f, "nothing"), None);
        f.usage.get_mut(&said).unwrap().total_tokens = 0;
        assert_eq!(line_for(&f, &reply), Some(words::first_output_after(2500)));
    }
}
