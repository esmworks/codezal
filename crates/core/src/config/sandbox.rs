//! The `sandbox` part of the config file: what commands may do beyond the project in the `sandbox` mode.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileSandbox {
    writable_roots: Option<Vec<String>>,
    network: Option<bool>,
}

/// What the `sandbox` mode lets commands do beyond the project (see [`super::MODE_SANDBOX`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSettings {
    /// More folders commands may write in, with everything under them.
    pub writable_roots: Vec<PathBuf>,
    /// Whether commands may reach other machines.
    pub network: bool,
}

impl Default for SandboxSettings {
    fn default() -> Self {
        SandboxSettings {
            writable_roots: Vec::new(),
            network: true,
        }
    }
}

/// Reads the `sandbox` value of the config file. What cannot be used is left out with a note in `problems`, so a
/// mistake there never stops codezal from starting.
pub(super) fn read(value: Option<Value>, problems: &mut Vec<String>) -> SandboxSettings {
    read_with_home(value, crate::prompt::user_home(), problems)
}

fn read_with_home(
    value: Option<Value>,
    user_home: Option<PathBuf>,
    problems: &mut Vec<String>,
) -> SandboxSettings {
    let file: FileSandbox = match value {
        None => FileSandbox::default(),
        Some(v) => serde_json::from_value(v).unwrap_or_else(|e| {
            problems.push(format!(
                "`sandbox` in the config file was left out ({e}); the defaults are used"
            ));
            FileSandbox::default()
        }),
    };
    let writable_roots = file
        .writable_roots
        .unwrap_or_default()
        .into_iter()
        .filter_map(|root| {
            let path = match (root.strip_prefix("~/"), &user_home) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(&root),
            };
            if path.is_absolute() {
                Some(path)
            } else {
                problems.push(format!(
                    "`sandbox.writableRoots` entry `{root}` was left out: name the folder by its full path"
                ));
                None
            }
        })
        .collect();
    SandboxSettings {
        writable_roots,
        network: file.network.unwrap_or(true),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roots_are_read_with_the_home_folder_and_relative_ones_are_left_out() {
        // Folders that are full paths on every system: `/opt/cache` has no drive and is not one on Windows.
        let base = std::env::temp_dir();
        let (home, cache) = (base.join("me"), base.join("cache"));
        let mut problems = Vec::new();
        let s = read_with_home(
            Some(json!({ "writableRoots": ["~/work", cache, "build"], "network": false })),
            Some(home.clone()),
            &mut problems,
        );
        assert_eq!(s.writable_roots, [home.join("work"), cache]);
        assert!(!s.network);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("`build`"), "{problems:?}");
    }

    #[test]
    fn a_wrong_value_falls_back_to_the_defaults_with_a_note() {
        let mut problems = Vec::new();
        assert_eq!(
            read_with_home(Some(json!({ "net": false })), None, &mut problems),
            SandboxSettings::default()
        );
        assert_eq!(problems.len(), 1);
        assert_eq!(
            read_with_home(None, None, &mut problems),
            SandboxSettings::default()
        );
        assert_eq!(problems.len(), 1);
    }
}
