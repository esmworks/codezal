//! The agents a chat can run on: Codezal's own, which works with the API keys of its providers and always runs, a
//! subscription's (the vendor's own program, signed in with that program's login), or another the config file
//! names, which runs beside it while a chat of its own is shown. The one new chats start on is picked in the home
//! screen's model list or under Settings › Connection and kept for the next start; `--agent` picks one for a single
//! run.

use std::path::PathBuf;

use codezal_client::{Launch, SUBSCRIPTIONS, Subscription, installed};
use rune::Tx;
use serde_json::Value;

use crate::host::Host;

/// The agent's file name beside this program, as the packages put it there.
const AGENT_FILE: &str = if cfg!(windows) {
    "codezal.exe"
} else {
    "codezal"
};

/// The codezal to run: the one asked for, else one beside this program (as in a release), else the PATH's.
pub fn codezal() -> PathBuf {
    if let Some(p) = crate::arg("--codezal").or_else(|| std::env::var("CODEZAL_BIN").ok()) {
        return PathBuf::from(p);
    }
    let beside = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join(AGENT_FILE)));
    beside
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("codezal"))
}

/// The `agents` of codezal's config file. Only the user's own file is read, since an entry is a program to run.
fn config() -> Result<Value, String> {
    let home =
        crate::sidebar::saved::home().ok_or("no home folder to find codezal's config file in")?;
    let file = home.join("config.json");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        // No file names no agents; the subscriptions need none.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
    };
    let config: Value =
        serde_json::from_str(&text).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    Ok(config.get("agents").cloned().unwrap_or(Value::Null))
}

/// Whether the config file has an entry of its own named `name`, which runs in place of the subscription of that
/// name; an unreadable file is taken to have one.
pub fn configured(name: &str) -> bool {
    config().map_or(true, |agents| agents.get(name).is_some())
}

/// Starts agent `name`: the config file's entry of that name, else the subscription of that name.
pub fn launch(name: &str) -> Result<Launch, String> {
    Launch::named(&config()?, name)
}

/// The agent new chats start on at first: the one `--agent` names, else the one picked last, else Codezal's own
/// (`None`). One picked last whose program is gone, or whose entry is, is passed over for Codezal's own rather
/// than leaving new chats on an agent that cannot start; it is still offered to pick again.
pub fn at_start(remembered: Option<&str>) -> Option<String> {
    if let Some(name) = crate::arg("--agent") {
        return Some(name);
    }
    let name = remembered?;
    launch(name).ok().filter(installed)?;
    Some(name.to_owned())
}

/// One agent the Connection page offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// Its name in `agents`; `None` for Codezal's own.
    pub name: Option<String>,
    pub title: String,
    /// The subscription it is, for its sign-in program and how to install it.
    pub subscription: Option<&'static Subscription>,
    /// Its program is there to start.
    pub installed: bool,
    /// Why it cannot be started as the config file has it.
    pub broken: Option<String>,
}

/// The subscriptions, then the config file's other agents. Read when the page opens: finding a program walks
/// the `PATH`.
pub fn choices() -> Vec<Choice> {
    let agents = config().unwrap_or(Value::Null);
    let mut out: Vec<Choice> = SUBSCRIPTIONS
        .iter()
        .map(|s| {
            let launch = s.launch(&agents);
            Choice {
                name: Some(s.name.to_owned()),
                title: s.title.to_owned(),
                subscription: Some(s),
                installed: launch.as_ref().is_ok_and(installed),
                broken: launch.err(),
            }
        })
        .collect();
    for name in codezal_client::agent_names(&agents) {
        if Subscription::named(&name).is_some() {
            continue;
        }
        let launch = Launch::from_config(&agents, &name);
        out.push(Choice {
            title: name.clone(),
            name: Some(name),
            subscription: None,
            installed: launch.as_ref().is_ok_and(installed),
            broken: launch.err(),
        });
    }
    out
}

/// Makes agent `name` (Codezal's own for `None`) the one new chats start on, and keeps it for the next start.
/// Chats already started stay with their own agent, the one shown too: the home screen moves to it at once.
pub fn switch(s: &mut Host, name: Option<String>, tx: &mut Tx) {
    if let Some(n) = &name
        && let Err(why) = launch(n)
    {
        s.settings.connection.error = Some(why);
        tx.instant();
        return;
    }
    s.settings.prefs.agent = name.clone();
    s.settings.save();
    s.settings.connection.error = None;
    if s.on_home() {
        s.use_agent(name);
    } else {
        s.new_agent = name;
    }
    tx.instant();
}
