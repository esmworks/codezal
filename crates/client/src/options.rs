//! A session's options in the forms the front ends read, whichever form the agent gave them in:
//!
//! - Models listed in the session's `models` and switched with `session/set_model`, an earlier form of ACP some
//!   agents still use, become the session's `model` option.
//! - How hard the model thinks, given as an option of category `thought_level` under a name of the agent's own,
//!   is shown as the `thinking` option and set under the agent's name.
//!
//! The front ends read options only from answers to requests, so adapting the answers here covers them.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

/// The requests whose answer describes a session, with its options.
const OPENS_SESSION: &[&str] = &[
    "session/new",
    "session/load",
    "session/resume",
    "session/fork",
];

pub const SET_MODEL: &str = "session/set_model";
const SET_CONFIG_OPTION: &str = "session/set_config_option";

/// The name the front ends know the thinking level by.
const THINKING: &str = "thinking";

#[derive(Default)]
struct Sessions {
    /// The `model` option made for each session whose agent listed its models in `models`.
    models: HashMap<String, Value>,
    /// The agent's own name for the thinking level, by session, where it is not [`THINKING`].
    thinking: HashMap<String, String>,
}

#[derive(Default)]
pub(crate) struct Options(Mutex<Sessions>);

impl Options {
    /// Puts the options of the answer to `method` in the front ends' forms, and remembers what that takes for
    /// the session. `asked` is the session the request named; a new session's id is in the answer.
    pub fn adapt(&self, method: &str, asked: Option<&str>, answer: &mut Value) {
        let opens = OPENS_SESSION.contains(&method);
        if !opens && method != SET_CONFIG_OPTION {
            return;
        }
        let Some(sid) = answer["sessionId"].as_str().or(asked).map(str::to_string) else {
            return;
        };
        let Ok(mut sessions) = self.0.lock() else {
            return;
        };
        if let Some(own) = rename_thinking(answer) {
            sessions.thinking.insert(sid.clone(), own);
        }
        if !opens {
            return;
        }
        let Some(option) = option_from(answer) else {
            return;
        };
        if let Some(list) = answer
            .as_object_mut()
            .map(|o| o.entry("configOptions").or_insert_with(|| json!([])))
            .and_then(Value::as_array_mut)
        {
            list.push(option.clone());
        }
        sessions.models.insert(sid, option);
    }

    /// For a change of the `model` option of a session whose agent switches models with `session/set_model`:
    /// the session and the model to switch to.
    pub fn switch(&self, method: &str, params: &Value) -> Option<(String, String)> {
        if method != SET_CONFIG_OPTION || params["configId"] != "model" {
            return None;
        }
        let sid = params["sessionId"].as_str()?;
        let value = params["value"].as_str()?;
        let sessions = self.0.lock().ok()?;
        sessions
            .models
            .contains_key(sid)
            .then(|| (sid.to_string(), value.to_string()))
    }

    /// What `session/set_config_option` would have answered once the session switched to `value`: its options,
    /// the model now `value`.
    pub fn switched(&self, sid: &str, value: &str) -> Value {
        let Ok(mut sessions) = self.0.lock() else {
            return json!({});
        };
        let Some(option) = sessions.models.get_mut(sid) else {
            return json!({});
        };
        option["currentValue"] = json!(value);
        json!({"configOptions": [option.clone()]})
    }

    /// A change of the `thinking` option goes under the agent's own name for it.
    pub fn outgoing(&self, method: &str, mut params: Value) -> Value {
        if method != SET_CONFIG_OPTION
            || params.get("configId").and_then(Value::as_str) != Some(THINKING)
        {
            return params;
        }
        let own = params
            .get("sessionId")
            .and_then(Value::as_str)
            .and_then(|sid| {
                let sessions = self.0.lock().ok()?;
                sessions.thinking.get(sid).cloned()
            });
        if let (Some(own), Some(fields)) = (own, params.as_object_mut()) {
            fields.insert("configId".to_string(), json!(own));
        }
        params
    }
}

/// Renames the option of category `thought_level` to [`THINKING`] when no option has that name already, and
/// gives the agent's own name for it.
fn rename_thinking(answer: &mut Value) -> Option<String> {
    // `get_mut`, since indexing would add the field as null where the agent gave none.
    let list = answer.get_mut("configOptions")?.as_array_mut()?;
    if list.iter().any(|o| o["id"] == THINKING) {
        return None;
    }
    let option = list.iter_mut().find(|o| o["category"] == "thought_level")?;
    let own = option["id"].as_str()?.to_string();
    option["id"] = json!(THINKING);
    Some(own)
}

/// The `model` option for an answer that lists models in `models` and has no option of that category already.
fn option_from(answer: &Value) -> Option<Value> {
    let models = answer.pointer("/models/availableModels")?.as_array()?;
    let has_option = answer
        .get("configOptions")
        .and_then(Value::as_array)
        .is_some_and(|l| {
            l.iter().any(|o| {
                o.get("id").and_then(Value::as_str) == Some("model")
                    || o.get("category").and_then(Value::as_str) == Some("model")
            })
        });
    if has_option || models.is_empty() {
        return None;
    }
    let options: Vec<Value> = models
        .iter()
        .filter_map(|m| {
            let id = m.get("modelId")?.as_str()?;
            let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
            let mut o = json!({"value": id, "name": name});
            if let (Some(d), Some(fields)) = (
                m.get("description").and_then(Value::as_str),
                o.as_object_mut(),
            ) {
                fields.insert("description".to_string(), json!(d));
            }
            Some(o)
        })
        .collect();
    let current = answer
        .pointer("/models/currentModelId")
        .and_then(Value::as_str)
        .or_else(|| {
            options
                .first()
                .and_then(|o| o.get("value"))
                .and_then(Value::as_str)
        })?
        .to_string();
    Some(json!({
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": current,
        "options": options,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed() -> Value {
        json!({
            "sessionId": "s1",
            "models": {
                "availableModels": [
                    {"modelId": "auto", "name": "Auto", "description": "it decides"},
                    {"modelId": "fast-1", "name": "fast-1"}
                ],
                "currentModelId": "auto"
            }
        })
    }

    #[test]
    fn models_listed_the_earlier_way_become_the_model_option() {
        let lists = Options::default();
        let mut answer = listed();
        lists.adapt("session/new", None, &mut answer);
        let option = &answer["configOptions"][0];
        assert_eq!(option["id"], "model");
        assert_eq!(option["currentValue"], "auto");
        assert_eq!(option["options"][1]["value"], "fast-1");
        assert_eq!(option["options"][0]["description"], "it decides");
        // Choosing one goes to `session/set_model`, and the answer is the option with its new value.
        let change = json!({"sessionId": "s1", "configId": "model", "value": "fast-1"});
        assert_eq!(
            lists.switch(SET_CONFIG_OPTION, &change),
            Some(("s1".into(), "fast-1".into()))
        );
        assert_eq!(
            lists.switched("s1", "fast-1")["configOptions"][0]["currentValue"],
            "fast-1"
        );
        // Another option, or another session, goes as it was asked.
        let thinking = json!({"sessionId": "s1", "configId": "thinking", "value": "high"});
        assert_eq!(lists.switch(SET_CONFIG_OPTION, &thinking), None);
        let other = json!({"sessionId": "s2", "configId": "model", "value": "fast-1"});
        assert_eq!(lists.switch(SET_CONFIG_OPTION, &other), None);
    }

    #[test]
    fn an_opened_session_is_named_by_the_request_and_a_model_option_is_kept() {
        let lists = Options::default();
        let mut answer = listed();
        answer.as_object_mut().unwrap().remove("sessionId");
        lists.adapt("session/load", Some("s9"), &mut answer);
        let change = json!({"sessionId": "s9", "configId": "model", "value": "auto"});
        assert!(lists.switch(SET_CONFIG_OPTION, &change).is_some());
        // An agent that already has a model option is left as it answered.
        let lists = Options::default();
        let mut answer = listed();
        answer["configOptions"] = json!([{"id": "model", "currentValue": "x", "options": []}]);
        let before = answer.clone();
        lists.adapt("session/new", None, &mut answer);
        assert_eq!(answer, before);
        // Answers to other requests are not touched.
        let mut answer = listed();
        lists.adapt("session/prompt", None, &mut answer);
        assert!(answer.get("configOptions").is_none());
    }

    #[test]
    fn a_thought_level_option_is_the_thinking_option_under_the_agent_s_name() {
        let opts = Options::default();
        let mut answer = json!({
            "sessionId": "s1",
            "configOptions": [
                {"id": "model", "category": "model", "currentValue": "m", "options": []},
                {"id": "thought_level", "category": "thought_level", "currentValue": "high", "options": []}
            ]
        });
        opts.adapt("session/new", None, &mut answer);
        assert_eq!(answer["configOptions"][1]["id"], "thinking");
        let change = json!({"sessionId": "s1", "configId": "thinking", "value": "low"});
        assert_eq!(
            opts.outgoing(SET_CONFIG_OPTION, change)["configId"],
            "thought_level"
        );
        // The answer to the change lists it under the agent's name again.
        let mut changed =
            json!({"configOptions": [{"id": "thought_level", "category": "thought_level"}]});
        opts.adapt(SET_CONFIG_OPTION, Some("s1"), &mut changed);
        assert_eq!(changed["configOptions"][0]["id"], "thinking");
        // Another session, or an agent with an option named `thinking`, is left as it is.
        let other = json!({"sessionId": "s2", "configId": "thinking", "value": "low"});
        assert_eq!(
            opts.outgoing(SET_CONFIG_OPTION, other)["configId"],
            "thinking"
        );
        let mut own = json!({
            "sessionId": "s3",
            "configOptions": [
                {"id": "thinking", "category": "thought_level"},
                {"id": "effort", "category": "thought_level"}
            ]
        });
        let before = own.clone();
        opts.adapt("session/new", None, &mut own);
        assert_eq!(own, before);
    }
}
