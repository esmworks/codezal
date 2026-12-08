//! The chats started here with another agent. That agent keeps each chat's history and opens it again, but it
//! lists every session of its own program, those started elsewhere too; the window lists only the chats started in
//! it, so this record says which they are, on which agent, in which folder, and what they are called. It is read
//! without starting any program, so the sidebar shows them beside Codezal's own chats from the start. It also keeps
//! the models each agent offered last, which it tells only in an open session's options, so the model list can
//! offer them before that agent's program runs.
//!
//! A chat moved to another agent (see [`crate::handoff`]) is listed by its latest session, and the record keeps
//! the ones before it, which the list leaves out.
//!
//! Kept in `desktop-chats.json` of codezal's home, a file of its own beside the window's other files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    pub session_id: String,
    /// The agent's name in `agents`, or the subscription's.
    pub agent: String,
    pub cwd: String,
    #[serde(default)]
    pub title: Option<String>,
    /// The title was given in the window, so the agent's own titles leave it.
    #[serde(default)]
    pub named: bool,
    /// Archived in the window; that agent keeps no archive.
    #[serde(default)]
    pub archived: bool,
    /// RFC 3339, when it last had a message or an answer.
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub chats: Vec<Chat>,
    /// By agent name, the models its last session offered: each one's value and name.
    #[serde(default)]
    pub models: BTreeMap<String, Vec<(String, String)>>,
    /// By the latest session of a chat moved to another agent, its sessions before, oldest first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub continued: BTreeMap<String, Vec<Part>>,
}

/// One of a moved chat's sessions, and its agent: Codezal's own for `None`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub session_id: String,
    #[serde(default)]
    pub agent: Option<String>,
}

pub fn path() -> Option<PathBuf> {
    crate::sidebar::saved::home().map(|h| h.join("desktop-chats.json"))
}

impl Record {
    /// What was kept; an empty record when there is no file or it cannot be read.
    pub fn load(path: Option<&Path>) -> Record {
        path.and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Writes it whole beside the old file and moves it over, so a crash half way leaves the old one.
    pub fn store(&self, path: Option<&Path>) -> std::io::Result<()> {
        let Some(path) = path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)
    }

    pub fn get(&self, id: &str) -> Option<&Chat> {
        self.chats.iter().find(|c| c.session_id == id)
    }

    /// Notes that chat `id` on `agent` had a message or an answer now, adding it when it is new. A title given
    /// replaces the one kept.
    pub fn touch(&mut self, id: &str, agent: &str, cwd: &str, title: Option<&str>, now: &str) {
        match self.chats.iter_mut().find(|c| c.session_id == id) {
            Some(c) => {
                c.updated_at = now.to_owned();
                if let Some(t) = title {
                    c.title = Some(t.to_owned());
                }
            }
            None => self.chats.push(Chat {
                session_id: id.to_owned(),
                agent: agent.to_owned(),
                cwd: cwd.to_owned(),
                title: title.map(str::to_owned),
                named: false,
                archived: false,
                updated_at: now.to_owned(),
            }),
        }
    }

    /// Gives chat `id` the title typed for it in the window; whether it is one of the record's.
    pub fn rename(&mut self, id: &str, title: &str) -> bool {
        match self.chats.iter_mut().find(|c| c.session_id == id) {
            Some(c) => {
                c.title = Some(title.to_owned());
                c.named = true;
                true
            }
            None => false,
        }
    }

    /// Takes the title chat `id`'s agent gives it, unless one was typed for it; whether it changed.
    pub fn retitle(&mut self, id: &str, title: &str) -> bool {
        match self.chats.iter_mut().find(|c| c.session_id == id) {
            Some(c) if !c.named && c.title.as_deref() != Some(title) => {
                c.title = Some(title.to_owned());
                true
            }
            _ => false,
        }
    }

    /// Archives chat `id`, or takes it out of the archive; whether it is one of the record's.
    pub fn set_archived(&mut self, id: &str, on: bool) -> bool {
        match self.chats.iter_mut().find(|c| c.session_id == id) {
            Some(c) => {
                c.archived = on;
                true
            }
            None => false,
        }
    }

    /// Keeps the models agent `name` offers now; whether they differ from the ones kept.
    pub fn keep_models(&mut self, name: &str, models: Vec<(String, String)>) -> bool {
        if models.is_empty() || self.models.get(name) == Some(&models) {
            return false;
        }
        self.models.insert(name.to_owned(), models);
        true
    }

    /// Lists chat `to`, branched from chat `from` on the same agent, under `from`'s title: in `from`'s place
    /// when it `replaces` it, as going back does. Whether `from` is one of the record's.
    pub fn branch(&mut self, from: &str, to: &str, replaces: bool, now: &str) -> bool {
        let Some((i, mut c)) = self
            .chats
            .iter()
            .enumerate()
            .find(|(_, c)| c.session_id == from)
            .map(|(i, c)| (i, c.clone()))
        else {
            return false;
        };
        c.session_id = to.to_owned();
        c.updated_at = now.to_owned();
        c.archived = false;
        if replaces {
            if let Some(slot) = self.chats.get_mut(i) {
                *slot = c;
            }
        } else {
            c.named = false;
            self.chats.push(c);
        }
        true
    }

    /// Chat `parts` went on in session `id` of `agent` (Codezal's own for `None`): the list shows it by `id`, under
    /// the chat's title. Codezal's own lists a session of its own, so only another agent's is added here.
    pub fn continue_chat(
        &mut self,
        id: &str,
        agent: Option<&str>,
        cwd: &str,
        title: Option<&str>,
        parts: Vec<Part>,
        now: &str,
    ) {
        let left: Vec<&str> = parts.iter().map(|p| p.session_id.as_str()).collect();
        let archived = self
            .chats
            .iter()
            .any(|c| left.contains(&c.session_id.as_str()) && c.archived);
        self.chats
            .retain(|c| !left.contains(&c.session_id.as_str()));
        for p in &parts {
            self.continued.remove(&p.session_id);
        }
        if let Some(agent) = agent {
            self.chats.push(Chat {
                session_id: id.to_owned(),
                agent: agent.to_owned(),
                cwd: cwd.to_owned(),
                title: title.map(str::to_owned),
                // The agent would name it after the text it was sent.
                named: title.is_some(),
                archived,
                updated_at: now.to_owned(),
            });
        }
        self.continued.insert(id.to_owned(), parts);
    }

    /// Whether session `id` is one a chat went on from, which the list leaves out.
    fn left(&self, id: &str) -> bool {
        self.continued
            .values()
            .flatten()
            .any(|p| p.session_id == id)
    }

    /// Takes chat `id` off the list; its agent keeps its history. Whether it was one of the record's.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.chats.len();
        self.chats.retain(|c| c.session_id != id);
        self.chats.len() != before
    }

    /// The chats as rows of the list of sessions, in the shape Codezal's agent lists its own.
    fn rows(&self) -> impl Iterator<Item = Value> + '_ {
        self.chats
            .iter()
            .filter(|c| !self.left(&c.session_id))
            .map(|c| {
                json!({
                    "sessionId": c.session_id,
                    "cwd": c.cwd,
                    "title": c.title,
                    "updatedAt": c.updated_at,
                    "_meta": {"codezal": {"agent": c.agent, "archived": c.archived}},
                })
            })
    }

    /// Codezal's list of its own sessions with the record's chats among them, newest first.
    pub fn merge(&self, own: Vec<Value>) -> Vec<Value> {
        let mut all: Vec<Value> = own
            .into_iter()
            .filter(|v| {
                v["sessionId"]
                    .as_str()
                    .is_none_or(|id| self.get(id).is_none() && !self.left(id))
            })
            .chain(self.rows())
            .collect();
        let when = |v: &Value| {
            v["updatedAt"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.timestamp_millis())
                .unwrap_or(i64::MIN)
        };
        all.sort_by_key(|v| std::cmp::Reverse(when(v)));
        all
    }
}

#[cfg(test)]
mod tests {
    use super::Record;
    use serde_json::json;

    #[test]
    fn chats_on_other_agents_are_listed_with_codezal_s_own_newest_first() {
        let mut r = Record::default();
        r.touch("c1", "claude", "/p", None, "2026-12-07T10:00:00+00:00");
        r.touch(
            "c1",
            "claude",
            "/p",
            Some("Hello"),
            "2026-12-07T12:00:00+00:00",
        );
        r.touch("g1", "gemini", "/q", Some("Old"), "2026-12-01T09:00:00Z");
        assert_eq!(r.chats.len(), 2);
        let own = vec![
            json!({"sessionId": "z1", "cwd": "/p", "updatedAt": "2026-12-07T11:00:00Z"}),
            json!({"sessionId": "z2", "cwd": "/p"}),
        ];
        let all = r.merge(own);
        let ids: Vec<&str> = all
            .iter()
            .map(|v| v["sessionId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["c1", "z1", "g1", "z2"]);
        assert_eq!(all[0]["title"], "Hello");
        assert_eq!(all[0]["_meta"]["codezal"]["agent"], "claude");
        assert!(r.set_archived("c1", true) && !r.set_archived("z1", true));
        assert_eq!(r.merge(Vec::new())[0]["_meta"]["codezal"]["archived"], true);
        // The agent's titles replace one the window guessed, not one typed for it.
        assert!(
            r.retitle("c1", "Agent's") && r.get("c1").unwrap().title.as_deref() == Some("Agent's")
        );
        assert!(r.rename("g1", "New") && !r.rename("z1", "x"));
        assert!(
            !r.retitle("g1", "Agent's") && r.get("g1").unwrap().title.as_deref() == Some("New")
        );
        assert!(r.remove("g1") && !r.remove("g1"));
    }

    #[test]
    fn a_branch_is_listed_beside_its_chat_or_in_its_place_when_going_back() {
        let mut r = Record::default();
        r.touch("c1", "claude", "/p", Some("Hi"), "2026-12-07T10:00:00Z");
        r.rename("c1", "Named");
        assert!(r.branch("c1", "c2", false, "2026-12-07T11:00:00Z"));
        let b = r.get("c2").unwrap();
        assert_eq!(
            (b.title.as_deref(), b.named, b.agent.as_str()),
            (Some("Named"), false, "claude")
        );
        assert!(r.branch("c2", "c3", true, "2026-12-07T12:00:00Z"));
        assert!(r.get("c2").is_none() && r.get("c3").is_some() && r.chats.len() == 2);
        assert!(!r.branch("z1", "z2", false, "2026-12-07T12:00:00Z"));
    }

    #[test]
    fn a_moved_chat_is_listed_once_by_its_latest_session() {
        let mut r = Record::default();
        r.touch("c1", "claude", "/p", Some("Hi"), "2026-12-07T10:00:00Z");
        r.set_archived("c1", true);
        // Codezal's chat z1 went on with Claude in c1, then c1 with Gemini in g1.
        let part = |id: &str, agent: Option<&str>| super::Part {
            session_id: id.into(),
            agent: agent.map(str::to_owned),
        };
        r.continue_chat(
            "g1",
            Some("gemini"),
            "/p",
            Some("Hi"),
            vec![part("z1", None), part("c1", Some("claude"))],
            "2026-12-07T12:00:00Z",
        );
        let g = r.get("g1").unwrap();
        assert!(r.get("c1").is_none() && g.named && g.archived && g.agent == "gemini");
        let own = vec![
            json!({"sessionId": "z1", "cwd": "/p"}),
            json!({"sessionId": "z2", "cwd": "/p"}),
        ];
        let ids: Vec<String> = r
            .merge(own.clone())
            .iter()
            .map(|v| v["sessionId"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids, ["g1", "z2"]);
        // Back to Codezal's own in z3: Codezal lists it, and the chat's earlier sessions stay out.
        r.continue_chat(
            "z3",
            None,
            "/p",
            Some("Hi"),
            vec![
                part("z1", None),
                part("c1", Some("claude")),
                part("g1", Some("gemini")),
            ],
            "2026-12-07T13:00:00Z",
        );
        assert!(r.chats.is_empty() && r.continued.len() == 1);
        let mut own = own;
        own.push(json!({"sessionId": "z3", "cwd": "/p"}));
        let ids: Vec<String> = r
            .merge(own)
            .iter()
            .map(|v| v["sessionId"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids, ["z2", "z3"]);
    }

    #[test]
    fn the_record_comes_back_from_its_file_and_a_damaged_one_is_empty() {
        let dir = std::env::temp_dir().join(format!("czd-record-{}", std::process::id()));
        let path = dir.join("desktop-chats.json");
        let mut r = Record::default();
        r.touch("c1", "claude", "/p", Some("Hi"), "2026-12-07T10:00:00Z");
        let models = vec![("opus".to_owned(), "Opus".to_owned())];
        assert!(r.keep_models("claude", models.clone()));
        assert!(!r.keep_models("claude", models) && !r.keep_models("gemini", Vec::new()));
        r.store(Some(&path)).unwrap();
        assert_eq!(Record::load(Some(&path)), r);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Record::load(Some(&path)), Record::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
