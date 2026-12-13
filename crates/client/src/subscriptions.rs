//! The agents a front end offers for working on a subscription: each is the vendor's own program or its ACP
//! adapter, which signs in with that program's own login. Codezal starts the program and never signs in itself,
//! reads no token of it and asks for no password; the program's terms apply to it.
//!
//! An entry of the config file's `agents` with the same name takes the place of one, so its command, arguments
//! and variables can be changed there.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::Launch;

/// One subscription the front ends list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Subscription {
    /// Its name for `--agent` and in `agents`.
    pub name: &'static str,
    /// What the list shows.
    pub title: &'static str,
    /// The program whose sign-in it uses.
    pub via: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    /// How to install the program when it is missing, with the vendor's own program it signs in with. Codezal
    /// installs nothing itself: the program is of no use before the person signs in to it anyway.
    pub install: &'static str,
    /// The command that signs in to the vendor's program, which the person runs once.
    pub sign_in: &'static str,
    /// Variables to set to where a program is found on `PATH`, unless the environment sets them: the adapter
    /// then runs the person's own installation, signed in as they signed it in.
    pub finds: &'static [(&'static str, &'static str)],
    /// Variables set for it, unless the environment sets them.
    pub sets: &'static [(&'static str, &'static str)],
}

pub const SUBSCRIPTIONS: &[Subscription] = &[
    Subscription {
        name: "claude",
        title: "Claude",
        via: "Claude Code",
        program: "claude-agent-acp",
        args: &[],
        install: "npm install -g @anthropic-ai/claude-code @agentclientprotocol/claude-agent-acp",
        sign_in: "claude",
        // Without it the adapter looks for a copy of Claude Code it may not have been installed with.
        finds: &[("CLAUDE_CODE_EXECUTABLE", "claude")],
        // Its sessions keep Codezal's memory (see `memory`), which a memory of Claude Code's own would split.
        sets: &[("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")],
    },
    Subscription {
        name: "chatgpt",
        title: "ChatGPT",
        via: "Codex",
        program: "codex-acp",
        args: &[],
        install: "npm install -g @openai/codex @zed-industries/codex-acp",
        sign_in: "codex login",
        finds: &[],
        sets: &[],
    },
    Subscription {
        name: "gemini",
        title: "Gemini",
        via: "Antigravity CLI",
        program: "agy",
        args: &["acp"],
        install: "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        sign_in: "agy",
        finds: &[],
        sets: &[],
    },
];

impl Subscription {
    pub fn named(name: &str) -> Option<&'static Subscription> {
        SUBSCRIPTIONS.iter().find(|s| s.name == name)
    }

    /// How to start it: the config file's entry of its name, else its own program.
    pub fn launch(&self, agents: &Value) -> Result<Launch, String> {
        if agents.get(self.name).is_some() {
            return Launch::from_config(agents, self.name);
        }
        let env = self
            .finds
            .iter()
            .filter(|(var, _)| std::env::var_os(var).is_none())
            .filter_map(|(var, program)| {
                let found = find(
                    Path::new(program),
                    &std::env::var_os("PATH").unwrap_or_default(),
                )?;
                Some((var.to_string(), found.display().to_string()))
            })
            .chain(
                self.sets
                    .iter()
                    .filter(|(var, _)| std::env::var_os(var).is_none())
                    .map(|(var, value)| (var.to_string(), value.to_string())),
            )
            .collect();
        Ok(Launch {
            program: PathBuf::from(self.program),
            args: self.args.iter().map(|a| a.to_string()).collect(),
            env,
            name: Some(self.name.to_string()),
        })
    }
}

/// Whether `launch`'s program is there to start: a path that is a file, or a bare name found on `PATH`.
pub fn installed(launch: &Launch) -> bool {
    let program = &launch.program;
    if program.components().count() != 1 {
        return program.is_file();
    }
    let path = launch
        .env
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .map(|(_, v)| std::ffi::OsString::from(v))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    find(program, &path).is_some()
}

/// The first file `name` names in a folder of `path`, with Windows' program extensions where it has none.
fn find(name: &Path, path: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(path).find_map(|dir| found_in(&dir, name))
}

fn found_in(dir: &Path, name: &Path) -> Option<PathBuf> {
    let plain = dir.join(name);
    if plain.is_file() {
        return Some(plain);
    }
    if cfg!(windows) && name.extension().is_none() {
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        return exts
            .split(';')
            .filter(|e| !e.is_empty())
            .map(|e| dir.join(format!("{}{e}", name.display())))
            .find(|p| p.is_file());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_subscription_starts_its_own_program_unless_the_config_names_another() {
        let gemini = Subscription::named("gemini").unwrap();
        let own = gemini.launch(&Value::Null).unwrap();
        assert_eq!(own.command_line(), "agy acp");
        assert_eq!(own.name.as_deref(), Some("gemini"));
        let agents = json!({"gemini": {"command": "/opt/agy", "args": ["acp", "--sandbox"]}});
        assert_eq!(
            gemini.launch(&agents).unwrap().command_line(),
            "/opt/agy acp --sandbox"
        );
        assert!(Subscription::named("nobody").is_none());
    }

    #[test]
    fn claude_code_starts_without_a_memory_of_its_own() {
        let claude = Subscription::named("claude").unwrap();
        let env = claude.launch(&Value::Null).unwrap().env;
        if std::env::var_os("CLAUDE_CODE_DISABLE_AUTO_MEMORY").is_none() {
            assert!(env.contains(&("CLAUDE_CODE_DISABLE_AUTO_MEMORY".into(), "1".into())));
        }
    }

    #[test]
    fn a_missing_program_is_not_installed() {
        let dir = std::env::temp_dir().join(format!("codezal-subs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("some-agent");
        std::fs::write(&file, "").unwrap();
        let at = |program: PathBuf, path: &Path| Launch {
            program,
            args: Vec::new(),
            env: vec![("PATH".into(), path.display().to_string())],
            name: Some("x".into()),
        };
        assert!(installed(&at(file.clone(), &dir)));
        assert!(installed(&at(PathBuf::from("some-agent"), &dir)));
        assert!(!installed(&at(PathBuf::from("no-such-agent"), &dir)));
        assert!(!installed(&at(dir.join("no-such-agent"), &dir)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
