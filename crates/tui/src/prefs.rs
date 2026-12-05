//! The TUI's own choices that outlast a run, such as whether thoughts are shown whole. They are kept apart from the
//! agent's config, which the agent reads and the user edits, in one small JSON object: `{"showThoughts": true}`.
//! Keys this version does not know are kept when it writes the file.

use std::path::Path;

use serde_json::{Map, Value};

#[derive(Debug, Default, PartialEq)]
pub struct Prefs {
    /// Thoughts drawn whole instead of on one line each.
    pub show_thoughts: bool,
}

impl Prefs {
    /// The choices kept in `path`; the defaults when it is missing or cannot be read.
    pub fn load(path: &Path) -> Prefs {
        let object = read(path);
        Prefs {
            show_thoughts: object
                .get("showThoughts")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
        }
    }

    /// Writes the choices to `path`, keeping what else it holds. Written to a file of this process's own and
    /// renamed over it, so a reader never sees half of it.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut object = read(path);
        object.insert("showThoughts".into(), Value::Bool(self.show_thoughts));
        let text = serde_json::to_string_pretty(&Value::Object(object))?;
        let tmp = path.with_extension(format!("json.{}", std::process::id()));
        std::fs::write(&tmp, text + "\n")?;
        std::fs::rename(&tmp, path)
    }
}

fn read(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| match v {
            Value::Object(o) => Some(o),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_read_back_and_other_keys_are_kept() {
        let dir = std::env::temp_dir().join(format!("codezal-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tui.json");
        assert_eq!(Prefs::load(&path), Prefs::default());
        std::fs::write(&path, r#"{"later": 1}"#).unwrap();
        Prefs {
            show_thoughts: true,
        }
        .save(&path)
        .unwrap();
        assert!(Prefs::load(&path).show_thoughts);
        let kept: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(kept["later"], 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_is_not_an_object_reads_as_the_defaults() {
        let dir = std::env::temp_dir().join(format!("codezal-prefs-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tui.json");
        std::fs::write(&path, "[1, 2").unwrap();
        assert_eq!(Prefs::load(&path), Prefs::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
