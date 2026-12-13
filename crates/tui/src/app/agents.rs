//! Switching the agent the TUI drives, from `/providers`: Codezal's own, which works with the API keys of its
//! providers, a subscription (the vendor's own program, signed in with that program's login), or another agent the
//! config file names. The next agent starts beside the one in use, which is kept until the next answers, so a
//! program that is missing, signed out or slow costs nothing but the message saying so.

use std::path::PathBuf;

use super::*;
use crate::picker::{Row, AGENT_ROW};
use codezal_client::{installed, Launch, Subscription, SUBSCRIPTIONS};

/// The agents the TUI can switch between, and the one in use.
pub(crate) struct Agents {
    /// Codezal's own agent.
    pub own: Launch,
    /// The config file's `agents`.
    pub config: Value,
    pub home: PathBuf,
    /// The one in use, and where its stderr goes.
    pub current: Launch,
    pub log: PathBuf,
    /// The one starting, while it starts: its title, and the program whose sign-in it uses when it is a
    /// subscription's own.
    pub starting: Option<(String, Option<&'static str>)>,
    /// Keeps the one switched to for the next start.
    pub remember: crate::Remember,
    /// Codezal's providers as its agent last listed them, so `/providers` shows them on another agent too.
    pub providers: Vec<Value>,
    /// What to open once Codezal's own agent is back, for a provider picked while another was in use.
    pub then: Option<Then>,
}

/// A provider's screen to open after going back to Codezal's own agent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Then {
    /// Its models: it is connected.
    Models(String),
    /// The field for its key.
    Key(String),
    /// The steps of adding one at an address of the person's.
    Other,
}

/// The group of the subscriptions in `/providers`, between the providers connected and those not.
pub(super) const SUBSCRIPTION: &str = "Subscription";
const OTHER: &str = "Other agents";
const API: &str = "API keys";

/// What a started agent came to: its connection, or why it did not start.
pub(super) type Started = Result<(Arc<AcpClient>, mpsc::UnboundedReceiver<Event>), String>;

impl Agents {
    pub fn new(opts: &Options) -> Self {
        Agents {
            own: opts.own.clone(),
            config: opts.agents.clone(),
            home: opts.home.clone(),
            current: opts.agent.clone(),
            log: opts.log.clone(),
            starting: None,
            remember: opts.remember.clone(),
            providers: Vec::new(),
            then: None,
        }
    }

    /// The agent of row id `id` (without [`AGENT_ROW`]): Codezal's own for "", else the one of that name.
    fn launch(&self, id: &str) -> Result<Launch, String> {
        if id.is_empty() {
            return Ok(self.own.clone());
        }
        Launch::named(&self.config, id)
    }

    /// The `/providers` rows of the agents: the subscriptions, the config file's other agents, and Codezal's own
    /// while another is in use and Codezal's providers are not listed to go back with. The one in use is marked.
    pub fn rows(&self) -> Vec<Row> {
        let current = self.current.name.as_deref();
        let mut rows: Vec<Row> = SUBSCRIPTIONS
            .iter()
            .map(|s| {
                let detail = match s.launch(&self.config) {
                    Ok(l) if installed(&l) => format!("signs in with {}", s.via),
                    Ok(_) => format!("{} · not installed", s.via),
                    Err(e) => e,
                };
                agent_row(
                    s.name,
                    s.title,
                    detail,
                    SUBSCRIPTION,
                    current == Some(s.name),
                )
            })
            .collect();
        for name in codezal_client::agent_names(&self.config) {
            if Subscription::named(&name).is_some() {
                continue;
            }
            // The program's name: a whole command line would leave no room for the agent's.
            let detail = match Launch::from_config(&self.config, &name) {
                Ok(l) => {
                    let program = program_name(&l);
                    if installed(&l) {
                        program
                    } else {
                        format!("{program} · not installed")
                    }
                }
                Err(e) => e,
            };
            let row = agent_row(&name, &name, detail, OTHER, current == Some(name.as_str()));
            rows.push(row);
        }
        // Codezal's providers take it back to Codezal; only without them is Codezal itself the way back.
        if current.is_some() && self.providers.is_empty() {
            rows.push(agent_row(
                "",
                "Codezal",
                "its providers, with your API keys".into(),
                API,
                false,
            ));
        }
        rows
    }
}

/// The name of `launch`'s program, without its folder: short enough for a row or a line.
fn program_name(launch: &Launch) -> String {
    launch.program.file_name().map_or_else(
        || launch.program.display().to_string(),
        |f| f.to_string_lossy().into_owned(),
    )
}

fn agent_row(name: &str, title: &str, detail: String, group: &str, current: bool) -> Row {
    Row {
        id: format!("{AGENT_ROW}{name}"),
        title: title.to_string(),
        detail,
        group: group.to_string(),
        current,
        deletable: false,
        removes: false,
    }
}

/// Starts the agent the TUI opens with. The one picked last that does not start gives way to Codezal's own, which
/// `opts` then names, and the reason is returned to be said; one the command line asked for is an error.
pub(super) async fn start_first(
    opts: &mut Options,
) -> Result<(
    Arc<AcpClient>,
    mpsc::UnboundedReceiver<Event>,
    Option<String>,
)> {
    let why = match foreign::start(&opts.agent, &opts.own, &opts.log).await {
        Ok((client, events)) => return Ok((client, events, None)),
        Err(e) if opts.remembered && !opts.agent.is_codezal() => e,
        Err(e) => return Err(e),
    };
    let name = opts.agent.name.clone().unwrap_or_default();
    let title = Subscription::named(&name).map_or(name.clone(), |s| s.title.to_string());
    opts.agent = opts.own.clone();
    opts.log = crate::agent_log(&opts.home, &opts.agent);
    let (client, events) = foreign::start(&opts.agent, &opts.own, &opts.log).await?;
    Ok((
        client,
        events,
        Some(format!(
            "{title}, the agent picked last, did not start ({why:#}); this is Codezal's own, and /providers \
             switches back"
        )),
    ))
}

/// Where a group of `/providers` goes: the connected providers, then the subscriptions and other agents, then
/// the rest.
pub(super) fn group_order(group: &str) -> u8 {
    match group {
        "Connected" => 0,
        SUBSCRIPTION => 1,
        OTHER => 2,
        API => 3,
        _ => 4,
    }
}

impl App {
    /// Switches to the agent of `/providers` row `id` (with [`AGENT_ROW`]): starts it, and comes back through
    /// [`App::switched`] once it answers.
    pub(super) fn switch_agent(&mut self, id: &str) {
        let name = id.strip_prefix(AGENT_ROW).unwrap_or(id);
        let note = |app: &mut App, why: String| {
            if let Some(top) = app.picker.last_mut() {
                top.note = Some(why);
            }
        };
        if self.agent.current.name.as_deref().unwrap_or("") == name {
            self.picker.clear();
            return;
        }
        if !self.can_switch() {
            note(
                self,
                "a turn or a command is running; stop it with Esc first".into(),
            );
            return;
        }
        if self.agent.starting.is_some() {
            return;
        }
        let launch = match self.agent.launch(name) {
            Ok(l) => l,
            Err(e) => return note(self, e),
        };
        // A subscription the config's entry starts differently keeps its title, but its program is the entry's.
        let named = Subscription::named(name);
        let subscription = named.filter(|_| self.agent.config.get(name).is_none());
        if !launch.is_codezal() && !installed(&launch) {
            let why = match subscription {
                Some(s) => format!(
                    "{} is not installed. Install it with `{}`, run `{}` once to sign in, then choose {} again.",
                    s.program, s.install, s.sign_in, s.title
                ),
                None => format!("{} is not installed", program_name(&launch)),
            };
            // In the transcript, which wraps: the picker's one line would cut the command off.
            self.picker.clear();
            self.error(why);
            return;
        }
        let title = match named {
            Some(s) => s.title.to_string(),
            None if launch.is_codezal() => "Codezal".to_string(),
            None => name.to_string(),
        };
        if let Some(top) = self.picker.last_mut() {
            top.loading = true;
            top.note = None;
            top.info = Some(format!("starting {title}…"));
        }
        self.agent.starting = Some((title, subscription.map(|s| s.via)));
        let log = crate::agent_log(&self.agent.home, &launch);
        let (tx, own) = (self.done_tx.clone(), self.agent.own.clone());
        tokio::spawn(async move {
            let r = foreign::start(&launch, &own, &log)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Done::Started(launch, log, r));
        });
    }

    /// Goes back to Codezal's own agent for a provider picked on another, and opens `then` for it there.
    pub(super) fn switch_then(&mut self, then: Then) {
        self.agent.then = Some(then);
        self.switch_agent(AGENT_ROW);
        if self.agent.starting.is_none() {
            self.agent.then = None;
        }
    }

    /// `/providers` › Other: its steps, on Codezal's own agent, which is gone back to first if another is in use.
    pub(super) fn pick_other(&mut self) {
        if self.peer.codezal {
            self.open_other();
        } else {
            self.switch_then(Then::Other);
        }
    }

    /// Asks Codezal's own agent for its providers, starting it only for that, when another agent is in use and
    /// none were listed yet (it was the agent picked last).
    pub(super) fn list_own_providers(&self) {
        let (own, tx) = (self.agent.own.clone(), self.done_tx.clone());
        let log = crate::default_log(&self.agent.home);
        tokio::spawn(async move {
            let r = match foreign::start(&own, &own, &log).await {
                Ok((client, _events)) => {
                    let r = client.request(method::PROVIDERS_REACHABLE, json!({})).await;
                    client.shutdown().await;
                    r
                }
                Err(e) => Err(RpcError::internal(format!(
                    "Codezal's agent did not start: {e:#}"
                ))),
            };
            let _ = tx.send(Done::Providers(r));
        });
    }

    /// Whether nothing runs that the agent in use would leave unfinished: a turn, a question to the person, a
    /// command of theirs. Asked when a switch is asked for and again when the next agent answers, since the
    /// picker can be closed and a message sent while it starts.
    pub(super) fn can_switch(&self) -> bool {
        !self.busy() && self.permission.is_none() && self.question.is_none() && self.shell.is_none()
    }

    /// The agent started for a switch answered, or failed to. On an answer it takes the old one's place, which is
    /// given back to be stopped, and a new session opens with it; on a failure nothing changes.
    pub(super) async fn switched(
        &mut self,
        launch: Launch,
        log: PathBuf,
        client: Arc<AcpClient>,
    ) -> Arc<AcpClient> {
        let (title, via) = self.agent.starting.take().unwrap_or_default();
        // No turn runs: a switch waits for one to end. The old session stays saved with the old agent.
        let old = std::mem::replace(&mut self.client, client);
        self.session = None;
        self.peer = self.client.peer().cloned().unwrap_or_default();
        self.agent.current = launch;
        self.agent.log = log;

        // What the old agent said of itself and its session does not hold for the next.
        self.picker.clear();
        self.entries = vec![self.banner()];
        self.forget_turns();
        self.forget_shell();
        self.pending = None;
        self.title = None;
        self.commands.clear();
        self.modes.clear();
        self.mode.clear();
        self.before_plan = None;
        self.models.clear();
        self.model.clear();
        self.thinking.clear();
        self.thinkings.clear();
        self.providers.clear();
        self.jobs.clear();
        self.context = None;
        self.cost = None;
        self.tokens = (0, 0);
        self.cache_read = None;
        self.queued.clear();
        self.wake_pending = None;
        self.alarm = None;
        self.jobs_of = None;
        self.jobs_asked = false;
        self.instruction_files.clear();
        self.mcp_servers.clear();
        if self.new_session().await {
            let how = match via {
                Some(via) => format!("now on {title}, through {via} and its own sign-in"),
                None => format!("now on {title}"),
            };
            self.info(how);
        }
        let then = self.agent.then.take();
        if let Some(then) = then.filter(|_| self.peer.codezal && self.session.is_some()) {
            self.providers = self.agent.providers.clone();
            match then {
                Then::Models(id) => self.open_models(Some(id)),
                Then::Key(id) => self.open_key(&id),
                Then::Other => self.open_other(),
            }
        }
        if let Err(e) = (self.agent.remember)(self.agent.current.name.as_deref()) {
            self.error(format!("the next start will not remember this agent: {e}"));
        }
        old
    }

    /// A switch whose agent did not start.
    pub(super) fn not_switched(&mut self, why: String) {
        let (title, _) = self.agent.starting.take().unwrap_or_default();
        self.agent.then = None;
        match self
            .picker
            .iter_mut()
            .rev()
            .find(|s| s.kind == crate::picker::Kind::Providers)
        {
            Some(top) => {
                top.loading = false;
                top.info = None;
                top.note = Some(format!("{title} did not start: {why}"));
            }
            None => self.error(format!("{title} did not start: {why}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agents(current: Option<&str>, config: Value) -> Agents {
        let own = Launch::codezal(PathBuf::from("/bin/codezal"));
        let current = match current {
            Some(n) => Launch::named(&config, n).unwrap(),
            None => own.clone(),
        };
        Agents {
            own,
            config,
            home: PathBuf::from("/tmp"),
            current,
            log: PathBuf::from("/tmp/agent.log"),
            starting: None,
            remember: Arc::new(|_| Ok(())),
            providers: Vec::new(),
            then: None,
        }
    }

    #[test]
    fn the_subscriptions_come_first_then_other_agents_and_codezal_while_on_another() {
        let config = json!({"local": {"command": "local-acp"}, "claude": {"command": "/no/such/claude-acp"}});
        let rows = agents(None, config.clone()).rows();
        let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Claude", "ChatGPT", "Gemini", "local"]);
        assert!(rows
            .iter()
            .all(|r| r.id.starts_with(AGENT_ROW) && !r.deletable && !r.current));
        assert_eq!(rows[0].group, SUBSCRIPTION);
        // The config's entry of a subscription's name is what starts it.
        assert_eq!(rows[0].detail, "Claude Code · not installed");
        assert_eq!(rows[3].group, OTHER);
        assert_eq!(rows[3].detail, "local-acp · not installed");
        // On another agent, that one is marked and Codezal's own is there to go back to.
        let mut on_gemini = agents(Some("gemini"), config);
        let rows = on_gemini.rows();
        assert!(rows[2].current);
        let back = rows.last().unwrap();
        assert_eq!((back.id.as_str(), back.group.as_str()), (AGENT_ROW, API));
        // With Codezal's providers listed, they are the way back.
        on_gemini.providers = vec![json!({"providerId": "openai"})];
        assert!(on_gemini.rows().iter().all(|r| r.id != AGENT_ROW));
        assert!(group_order("Connected") < group_order(SUBSCRIPTION));
        assert!(group_order(SUBSCRIPTION) < group_order("Not connected"));
    }
}
