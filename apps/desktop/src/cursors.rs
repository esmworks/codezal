//! Where a chat on another agent can be branched: ACP's session cursors, which the agent announces with a
//! `cursor_update` anchored before or after something it showed.
//!
//! Each cursor is matched to the person's message it lies before by what it is anchored to, never by its order: a
//! cursor matched to the wrong message would branch the conversation somewhere else. In a replayed history a cursor
//! lies before the message, which carries the agent's id for it. A message sent in the window carries none, so the
//! agent anchors its cursor after the last thing it showed before it; a message that starts like a command gets no
//! cursor then, and is passed over. One that matches nothing offers no branching.

use std::collections::HashMap;

use serde_json::Value;

/// Something the agent showed that a cursor can be anchored to: its kind (`agent_message`, `tool_call`, …) and id.
type Entity = (String, String);

struct Said {
    id: String,
    /// The agent's id for the message, which a replayed one has.
    theirs: Option<String>,
    /// What the agent had shown last when it was sent, for a cursor anchored after that to find it.
    after: Option<Entity>,
    /// Sent in the window, and not a command: the agent anchors a cursor for it after what it showed before it.
    anchored_after: bool,
}

#[derive(Default)]
pub struct Cursors {
    last: Option<Entity>,
    said: Vec<Said>,
    /// The cursor before each message that can be branched at, by the message's id.
    at: HashMap<String, String>,
}

impl Cursors {
    /// The agent showed `kind` with `id`.
    pub fn saw(&mut self, kind: &str, id: Option<&str>) {
        if let Some(id) = id {
            self.last = Some((kind.to_owned(), id.to_owned()));
        }
    }

    /// The person's message `id` was shown: with the agent's id for it when it was replayed.
    pub fn said(&mut self, id: &str, theirs: Option<&str>, text: &str) {
        self.said.push(Said {
            id: id.to_owned(),
            theirs: theirs.map(str::to_owned),
            after: self.last.clone(),
            anchored_after: theirs.is_none() && !text.trim_start().starts_with('/'),
        });
        // The agent does not count a message sent in the window as shown: its next cursor still lies after what
        // it showed before.
        self.saw("user_message", theirs);
    }

    /// The agent announced cursor `id` at `anchor`; one that cannot `fork` is passed over.
    pub fn announced(&mut self, id: &str, anchor: &Value, capabilities: &Value) {
        if capabilities.get("fork").is_none() {
            return;
        }
        let kind = anchor["type"].as_str().unwrap_or_default();
        let Some(on) = ["messageId", "toolCallId", "compactionId"]
            .iter()
            .find_map(|k| anchor[*k].as_str())
        else {
            return;
        };
        let said = match anchor["position"].as_str() {
            Some("before") if kind == "user_message" => {
                self.said.iter().find(|s| s.theirs.as_deref() == Some(on))
            }
            Some("after") => {
                let entity = Some((kind.to_owned(), on.to_owned()));
                self.said
                    .iter()
                    .find(|s| s.anchored_after && s.after == entity && !self.at.contains_key(&s.id))
            }
            _ => None,
        };
        if let Some(s) = said {
            self.at.insert(s.id.clone(), id.to_owned());
        }
    }

    /// The cursor before message `id`, when it can be branched at.
    pub fn before(&self, id: &str) -> Option<&str> {
        self.at.get(id).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::Cursors;
    use serde_json::json;

    fn fork() -> serde_json::Value {
        json!({"fork": {}})
    }

    #[test]
    fn a_replayed_message_takes_the_cursor_anchored_before_it() {
        let mut c = Cursors::default();
        c.said("u1", Some("m1"), "first");
        c.saw("agent_message", Some("a1"));
        c.said("u2", Some("m2"), "second");
        c.announced(
            "k2",
            &json!({"type": "user_message", "messageId": "m2", "position": "before"}),
            &fork(),
        );
        assert_eq!((c.before("u1"), c.before("u2")), (None, Some("k2")));
    }

    #[test]
    fn a_message_sent_here_takes_the_cursor_after_what_came_before_it() {
        let mut c = Cursors::default();
        c.said("u1", Some("m1"), "first");
        c.saw("agent_message", Some("a1"));
        // A command gets no cursor; the message after it takes the one anchored after the same answer.
        c.said("u2", None, "/compact");
        c.said("u3", None, "third");
        c.announced(
            "k3",
            &json!({"type": "agent_message", "messageId": "a1", "position": "after"}),
            &fork(),
        );
        assert_eq!((c.before("u2"), c.before("u3")), (None, Some("k3")));
    }

    #[test]
    fn a_cursor_that_matches_nothing_or_cannot_fork_is_passed_over() {
        let mut c = Cursors::default();
        c.said("u1", Some("m1"), "first");
        c.announced(
            "k9",
            &json!({"type": "user_message", "messageId": "nope", "position": "before"}),
            &fork(),
        );
        c.announced(
            "k1",
            &json!({"type": "user_message", "messageId": "m1", "position": "before"}),
            &json!({}),
        );
        assert_eq!(c.before("u1"), None);
    }
}
