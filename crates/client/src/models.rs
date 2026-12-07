//! Agents that list a session's models in its `models` field and switch them with `session/set_model`, an earlier
//! form of ACP some agents still use. The front ends see those models as the session's `model` option, the form
//! ACP has now, so one model picker serves both.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

/// The requests whose answer describes a session, with its models.
const OPENS_SESSION: &[&str] = &[
    "session/new",
    "session/load",
    "session/resume",
    "session/fork",
];

pub const SET_MODEL: &str = "session/set_model";
const SET_CONFIG_OPTION: &str = "session/set_config_option";

/// The `model` option made for each session whose agent listed its models in `models`.
#[derive(Default)]
pub(crate) struct ModelLists(Mutex<HashMap<String, Value>>);

impl ModelLists {
    /// Gives the answer to `method` a `model` option when it lists the session's models only in `models`, and
    /// remembers that the session switches models with `session/set_model`. `asked` is the session the request
    /// named; a new session's id is in the answer.
    pub fn adapt(&self, method: &str, asked: Option<&str>, answer: &mut Value) {
        if !OPENS_SESSION.contains(&method) {
            return;
        }
        let Some(option) = option_from(answer) else {
            return;
        };
        let Some(sid) = answer["sessionId"].as_str().or(asked).map(str::to_string) else {
            return;
        };
        let Some(obj) = answer.as_object_mut() else {
            return;
        };
        let options = obj.entry("configOptions").or_insert_with(|| json!([]));
        if let Some(list) = options.as_array_mut() {
            list.push(option.clone());
        }
        if let Ok(mut map) = self.0.lock() {
            map.insert(sid, option);
        }
    }

    /// For a change of the `model` option of such a session: the session and the model to switch to.
    pub fn switch(&self, method: &str, params: &Value) -> Option<(String, String)> {
        if method != SET_CONFIG_OPTION || params["configId"] != "model" {
            return None;
        }
        let sid = params["sessionId"].as_str()?;
        let value = params["value"].as_str()?;
        let map = self.0.lock().ok()?;
        map.contains_key(sid)
            .then(|| (sid.to_string(), value.to_string()))
    }

    /// What `session/set_config_option` would have answered once the session switched to `value`: its options,
    /// the model now `value`.
    pub fn switched(&self, sid: &str, value: &str) -> Value {
        let Ok(mut map) = self.0.lock() else {
            return json!({});
        };
        let Some(option) = map.get_mut(sid) else {
            return json!({});
        };
        option["currentValue"] = json!(value);
        json!({"configOptions": [option.clone()]})
    }
}

/// The `model` option for an answer that lists models in `models` and has no option of that category already.
fn option_from(answer: &Value) -> Option<Value> {
    let models = answer["models"]["availableModels"].as_array()?;
    let has_option = answer["configOptions"].as_array().is_some_and(|l| {
        l.iter()
            .any(|o| o["id"] == "model" || o["category"] == "model")
    });
    if has_option || models.is_empty() {
        return None;
    }
    let options: Vec<Value> = models
        .iter()
        .filter_map(|m| {
            let id = m["modelId"].as_str()?;
            let mut o = json!({"value": id, "name": m["name"].as_str().unwrap_or(id)});
            if let Some(d) = m["description"].as_str() {
                o["description"] = json!(d);
            }
            Some(o)
        })
        .collect();
    let current = answer["models"]["currentModelId"]
        .as_str()
        .or_else(|| options.first().and_then(|o| o["value"].as_str()))?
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
        let lists = ModelLists::default();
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
        let lists = ModelLists::default();
        let mut answer = listed();
        answer.as_object_mut().unwrap().remove("sessionId");
        lists.adapt("session/load", Some("s9"), &mut answer);
        let change = json!({"sessionId": "s9", "configId": "model", "value": "auto"});
        assert!(lists.switch(SET_CONFIG_OPTION, &change).is_some());
        // An agent that already has a model option is left as it answered.
        let lists = ModelLists::default();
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
}
