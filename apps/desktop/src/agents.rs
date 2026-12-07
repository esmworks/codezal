//! Which agent the window drives: Codezal's own, which works with the API keys of its providers, a subscription's
//! (the vendor's own program, signed in with that program's login), or another the config file names. One picked
//! under Settings › Connection starts in place of the one in use and is kept for the next start; `--agent` still
//! picks one for a single run.

use std::path::PathBuf;

use codezal_client::{Launch, SUBSCRIPTIONS, Subscription, installed};
use rune::Tx;
use serde_json::Value;

use crate::host::Host;

/// The codezal to run: the one asked for, else one beside this program (as in a release), else the PATH's.
pub fn codezal() -> PathBuf {
    if let Some(p) = crate::arg("--codezal").or_else(|| std::env::var("CODEZAL_BIN").ok()) {
        return PathBuf::from(p);
    }
    let beside = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join("codezal")));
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
    Ok(config["agents"].clone())
}

/// The agent to start with: the one `--agent` names, else the one picked last, else Codezal's own. One picked last
/// whose program is gone, or whose entry is, is passed over for Codezal's own rather than leaving the window on an
/// agent that cannot start; Settings › Connection still lists it to pick again.
pub fn at_start(remembered: Option<&str>) -> Result<Launch, String> {
    if let Some(name) = crate::arg("--agent") {
        return Launch::named(&config()?, &name);
    }
    let picked = remembered
        .and_then(|name| Launch::named(&config().ok()?, name).ok())
        .filter(installed);
    Ok(picked.unwrap_or_else(|| Launch::codezal(codezal())))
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

/// Starts agent `name` (Codezal's own for `None`) in place of the one in use, and keeps it for the next start.
pub fn switch(s: &mut Host, name: Option<String>, tx: &mut Tx) {
    let launch = match &name {
        None => Ok(Launch::codezal(codezal())),
        Some(n) => config().and_then(|agents| Launch::named(&agents, n)),
    };
    let launch = match launch {
        Ok(l) => l,
        Err(why) => {
            s.settings.connection.error = Some(why);
            tx.instant();
            return;
        }
    };
    s.settings.prefs.agent = name;
    s.settings.save();
    s.restart_agent(launch);
    crate::settings::close(s, tx);
}
