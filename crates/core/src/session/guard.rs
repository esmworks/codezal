//! Checks at the end of the model's answer that send it back once when it stopped short: an answer with no text
//! (some providers end a run of tool calls with an empty message, and the person would have to type "go on"), or a
//! task list it kept in this turn with steps still open (an unfinished list is easily taken for finished work).
//! Each is sent at most once a turn, so a model that stops again after it is let stop.

use codezal_providers::{Item, Part};
use serde_json::Value;

/// How a check's note starts: it is the agent's, not the person's.
pub(crate) const CHECK_NOTE: &str = "[Check: sent by the agent, not the user. ";

/// The tool that keeps the task list.
const PLAN_TOOL: &str = "update_plan";

/// The checks already sent in this turn.
#[derive(Default)]
pub(super) struct Sent {
    empty: bool,
    open_steps: bool,
}

/// The note that sends the model back after `answer`, given the history `items`, or `None` when the turn may end.
pub(super) fn next(items: &[Item], answer: &str, sent: &mut Sent) -> Option<String> {
    if answer.trim().is_empty() && !sent.empty {
        sent.empty = true;
        return Some(format!(
            "{CHECK_NOTE}]\nYour last answer was empty. Finish the task, or tell the user what was done and what is \
             left."
        ));
    }
    if !sent.open_steps {
        let open = open_steps(this_turn(items));
        if !open.is_empty() {
            sent.open_steps = true;
            let list: String = open.iter().map(|s| format!("\n- {s}")).collect();
            return Some(format!(
                "{CHECK_NOTE}]\nThe task list you kept in this turn still has open steps:{list}\n\nFinish them and \
                 mark them completed, or tell the user why they stay open."
            ));
        }
    }
    None
}

/// The items since the person last wrote: notes the agent put in (news, hooks, checks) do not start a turn.
fn this_turn(items: &[Item]) -> &[Item] {
    let start = items.iter().rposition(|it| match it {
        Item::User { content, .. } => {
            let text: String = content
                .iter()
                .filter_map(|p| match p {
                    Part::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            !super::wake::is_news(&text) && !text.starts_with(super::HOOK_NOTE)
        }
        _ => false,
    });
    start.and_then(|s| items.get(s..)).unwrap_or(items)
}

/// The steps not completed in the last task list sent in `turn`; none when no list was sent in it.
fn open_steps(turn: &[Item]) -> Vec<String> {
    let Some(args) = turn.iter().rev().find_map(|it| match it {
        Item::ToolCall {
            name, arguments, ..
        } if name == PLAN_TOOL => Some(arguments),
        _ => None,
    }) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(args) else {
        return Vec::new();
    };
    v.get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| s.get("status").and_then(Value::as_str) != Some("completed"))
        .filter_map(|s| s.get("content").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan(steps: Value) -> Item {
        Item::ToolCall {
            call_id: "p".into(),
            name: PLAN_TOOL.into(),
            arguments: json!({ "steps": steps }).to_string(),
        }
    }

    #[test]
    fn an_empty_answer_is_sent_back_once() {
        let items = vec![Item::user_text("fix it")];
        let mut sent = Sent::default();
        let note = next(&items, "  ", &mut sent).unwrap();
        assert!(note.starts_with(CHECK_NOTE) && note.contains("empty"));
        assert!(super::super::wake::is_news(&note));
        assert_eq!(next(&items, "", &mut sent), None);
    }

    #[test]
    fn open_steps_of_this_turns_list_are_named_once() {
        let mut items = vec![
            Item::user_text("before"),
            plan(json!([{"content": "old", "status": "pending"}])),
            Item::user_text("fix it"),
            plan(json!([
                {"content": "read", "status": "completed"},
                {"content": "change", "status": "in_progress"},
                {"content": "test", "status": "pending"}
            ])),
        ];
        let mut sent = Sent::default();
        let note = next(&items, "Done.", &mut sent).unwrap();
        assert!(
            note.contains("- change\n- test") && !note.contains("read"),
            "{note}"
        );
        assert_eq!(next(&items, "Done.", &mut sent), None);
        // A list finished in the turn, or one only from an earlier turn, sends nothing.
        items.push(plan(json!([{"content": "change", "status": "completed"}])));
        assert_eq!(next(&items, "Done.", &mut Sent::default()), None);
        let earlier = &items[..3];
        assert_eq!(next(earlier, "Done.", &mut Sent::default()), None);
    }
}
