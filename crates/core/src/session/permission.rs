//! What a call needs allowed and whether earlier answers or kept rules cover it, the question put to the user,
//! and what "always" and "never" remember.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codezal_protocol::{
    PermissionOption, PermissionOutcome, RequestPermissionRequest, SessionUpdate, ToolCallContent,
    ToolCallStatus, ToolCallUpdate, ToolKind,
};
use codezal_tools::command::{self, Rule};
use codezal_tools::{parse_args, Approval, Registry, SessionModel, Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::config::{MODE_AUTO, MODE_FULL_ACCESS, MODE_PLAN, MODE_SANDBOX};
use crate::folders::{self, Folders};
use crate::{Client, Engine};

use super::auto::Review;
use super::calls::Ready;
use super::{
    Session, State, ToolCallItem, CANCELLED_RESULT, REFUSED_BY_HOOK, REFUSED_BY_RULE,
    REJECTED_RESULT,
};

/// What a call needs allowed in the asking mode.
#[derive(Debug, Default)]
struct Request {
    /// The tool's own approval, when the tool is asked about at all.
    tool: Option<Approval>,
    /// Places outside the working folder it reaches, as [`folders::real`] paths.
    outside: Vec<PathBuf>,
    /// Whether it names a place that cannot be known before it runs (`$HOME/x`).
    unknown: bool,
}

/// What answering "always allow" remembers: the tool, rules for shell commands, a site to fetch from, folders
/// outside the working one.
#[derive(Debug, Default, PartialEq)]
struct Remember {
    tool: bool,
    rules: Vec<Rule>,
    site: Option<String>,
    folders: Vec<PathBuf>,
}

impl Remember {
    /// What "always" would remember for a call, or `None` when it is not offered.
    fn offer(req: &Request) -> Option<Remember> {
        if req.unknown {
            return None;
        }
        let mut r = Remember::default();
        match &req.tool {
            Some(Approval::Tool) => r.tool = true,
            Some(Approval::Commands(commands)) => {
                r.rules = commands
                    .iter()
                    .map(|cmd| command::rule(cmd))
                    .collect::<Option<_>>()?
            }
            Some(Approval::Site(site)) => r.site = Some(site.clone()),
            Some(Approval::Once) => return None,
            None => {}
        }
        for path in &req.outside {
            let folder = folders::boundary(path)?;
            if !r.folders.contains(&folder) {
                r.folders.push(folder);
            }
        }
        Some(r)
    }

    /// The same as rules kept for the project.
    fn rules(&self, tool: &str) -> Vec<crate::permissions::Rule> {
        use crate::permissions::Rule as R;
        let mut out = Vec::new();
        if self.tool {
            out.push(R::Tool(tool.to_string()));
        }
        out.extend(self.rules.iter().cloned().map(R::Command));
        out.extend(self.site.iter().cloned().map(R::Site));
        out.extend(self.folders.iter().cloned().map(R::Folder));
        out
    }

    /// What "never" would refuse from now on: the tool, the command's first words or the site, when the call comes
    /// to one of them alone. A call of several commands offers none, since refusing all of them for one is more than
    /// was asked.
    fn refusal(tool: &str, req: &Request) -> Option<crate::permissions::Rule> {
        use crate::permissions::Rule as R;
        if req.unknown || !req.outside.is_empty() {
            return None;
        }
        match &req.tool {
            Some(Approval::Tool) => Some(R::Tool(tool.to_string())),
            Some(Approval::Commands(commands)) => match commands.as_slice() {
                [only] => command::rule(only).map(R::Command),
                _ => None,
            },
            Some(Approval::Site(site)) => Some(R::Site(site.clone())),
            _ => None,
        }
    }

    /// The option's label, naming the rules and folders so the user sees what they allow.
    fn option_name(&self) -> String {
        let mut name = "Always allow".to_string();
        if !self.rules.is_empty() {
            let rules: Vec<String> = self.rules.iter().map(|r| format!("`{r}`")).collect();
            name = format!("{name} {}", rules.join(", "));
        }
        if let Some(site) = &self.site {
            name = format!("{name} {site}");
        }
        if !self.folders.is_empty() {
            let folders: Vec<String> = self.folders.iter().map(|f| folders::display(f)).collect();
            let join = if self.tool || !self.rules.is_empty() || self.site.is_some() {
                "; also files in"
            } else {
                " files in"
            };
            name = format!("{name}{join} {}", folders.join(", "));
        }
        name
    }
}

impl State {
    /// Whether earlier "always" answers, or rules kept beyond the session, cover this call.
    fn allows(&self, tool: &str, req: &Request, rules: &crate::permissions::Rules) -> bool {
        let tool_allowed = match &req.tool {
            None => true,
            Some(Approval::Tool) => self.always_allow.contains(tool) || rules.allows_tool(tool),
            Some(Approval::Commands(commands)) => {
                !commands.is_empty()
                    && commands.iter().all(|cmd| {
                        self.allowed_commands.iter().any(|r| r.covers(cmd))
                            || rules.allows_command(cmd)
                    })
            }
            Some(Approval::Site(site)) => {
                self.allowed_sites.contains(site) || rules.allows_site(site)
            }
            Some(Approval::Once) => false,
        };
        tool_allowed
            && !req.unknown
            && req.outside.iter().all(|p| {
                self.allowed_folders.iter().any(|f| p.starts_with(f)) || rules.allows_folder(p)
            })
    }

    fn remember(&mut self, tool: &str, what: Remember) {
        if what.tool {
            self.always_allow.insert(tool.to_string());
        }
        for r in what.rules {
            if !self.allowed_commands.contains(&r) {
                self.allowed_commands.push(r);
            }
        }
        if let Some(site) = what.site {
            if !self.allowed_sites.contains(&site) {
                self.allowed_sites.push(site);
            }
        }
        for f in what.folders {
            if !self.allowed_folders.contains(&f) {
                self.allowed_folders.push(f);
            }
        }
    }
}

/// Why a call does not run at all in this turn: plan mode, or a turn that may not change files.
fn refused_by_turn(mode: &str, read_only: bool, tool: &dyn Tool, name: &str) -> Option<String> {
    if mode == MODE_PLAN {
        return refused_in_plan(tool, name);
    }
    (read_only && tool.kind() == ToolKind::Edit).then(|| {
        format!(
            "This turn is a review, so `{name}` does not run: no file is changed during a review. Report the \
             change as a finding instead."
        )
    })
}

/// Why plan mode refuses a tool, or `None` when the tool may run there: nothing that changes files runs while
/// planning, and the to-do list waits for the plan to be carried out.
fn refused_in_plan(tool: &dyn Tool, name: &str) -> Option<String> {
    if tool.kind() == ToolKind::Edit {
        return Some(format!(
            "Plan mode is on, so `{name}` does not run: no file is changed while planning. Put this change in \
             the plan instead."
        ));
    }
    (name == "update_plan").then(|| {
        "Plan mode is on: give the plan in your answer, inside <proposed_plan> and </proposed_plan>. The to-do \
         list is for carrying it out."
            .to_string()
    })
}

/// The labels of the answers that are kept beyond the call, when they are offered, and why the call is asked
/// about when the mode says.
struct Kept {
    always: Option<String>,
    never: Option<String>,
    why: Option<String>,
}

/// Why auto mode asks about a call it never shows the reviewer.
const EVERY_MODE_REACH: &str =
    "it may delete outside the project or reach the saved API keys, which every mode asks about";
const EVERY_MODE_SEND: &str =
    "it may send a file or a command's output off this machine, which every mode asks about";
const SANDBOX_REFUSED: &str =
    "the sandbox refused part of it (a write outside the project, or the network); \
                               allowing runs it again outside the sandbox";
const SANDBOX_NAMES_OUTSIDE: &str =
    "it names a place outside the project, which the sandbox lets it read; \
     allowed, it still runs in the sandbox";
const EVERY_MODE_UNDECIDED: &str =
    "a permission rule refuses some commands, and this one cannot be told apart from them";

enum Permission {
    Allow,
    AllowAlways,
    /// Refused, with why when the client said so.
    Reject(Option<String>),
    RejectAlways(Option<String>),
    Cancelled,
}

/// The most characters of a client's reason for a refusal the model is told.
const MAX_REASON: usize = 2000;

/// A refused call's result. A client may refuse by a rule of its own or pass on what the person said; told only that
/// the user declined, the model asks the person about a refusal they never made, or tries the same again.
fn rejected(reason: Option<&str>) -> ToolOutput {
    ToolOutput::error(match reason {
        Some(r) => format!(
            "This tool call was refused: {}",
            r.chars().take(MAX_REASON).collect::<String>()
        ),
        None => REJECTED_RESULT.into(),
    })
}

impl Session {
    /// Everything before a call runs: its arguments, the review and the question in the asking modes, and the
    /// context it runs with. An error is the call's result, and the call does not run.
    pub(super) async fn prepare(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        registry: &Registry,
        c: &ToolCallItem,
        cancel: &CancellationToken,
    ) -> Result<Ready, Box<ToolOutput>> {
        let Some(tool) = registry.get(&c.name) else {
            return Err(Box::new(ToolOutput::error(format!(
                "there is no tool named `{}`",
                c.name
            ))));
        };
        let args = match parse_args(&c.arguments) {
            Ok(a) => a,
            Err(e) => return Err(Box::new(ToolOutput::error(e))),
        };
        // Refusals kept beyond the session hold in every mode.
        let (rules, problems) = crate::permissions::load(&eng.config, &self.cwd);
        for p in &problems {
            tracing::warn!("{p}");
        }
        let undecided = {
            let approval = tool.approval(&args);
            let (paths, _) = self.reach(tool.as_ref(), &approval, &args);
            let call = crate::permissions::Call {
                tool: &c.name,
                commands: match &approval {
                    Approval::Commands(c) => Some(c.as_slice()),
                    _ => None,
                },
                site: match &approval {
                    Approval::Site(s) => Some(s.as_str()),
                    _ => None,
                },
                paths: &paths,
            };
            match rules.verdict(&call) {
                crate::permissions::Verdict::Refused(rule) => {
                    return Err(Box::new(ToolOutput::error(format!(
                        "{REFUSED_BY_RULE} `{rule}`."
                    ))))
                }
                crate::permissions::Verdict::Ask => true,
                crate::permissions::Verdict::Free => false,
            }
        };
        let mode = self.state.lock().await.mode.clone();
        let read_only = self.read_only_turn();
        if let Some(why) = refused_by_turn(&mode, read_only, tool.as_ref(), &c.name) {
            return Err(Box::new(ToolOutput::error(why)));
        }
        // A turn that may not change files asks as plan mode does, whatever the session's mode: a command that
        // only reads runs, any other is asked about.
        let mode = if read_only {
            MODE_PLAN.to_string()
        } else {
            mode
        };
        // Before the person is asked, so that a call a hook refuses is not put to them.
        let hooks = crate::hooks::for_folder(&eng.config, &self.cwd);
        if !hooks.before_tool.is_empty() {
            let said = crate::hooks::run(
                &hooks.before_tool,
                crate::hooks::Event::BeforeTool,
                Some(&c.name),
                json!({ "tool": c.name, "input": args }),
                &self.hook_place(eng),
                cancel,
            )
            .await;
            if let Some(why) = said.blocked {
                return Err(Box::new(ToolOutput::error(format!(
                    "{REFUSED_BY_HOOK} {why}"
                ))));
            }
        }
        // A deletion that may reach outside the working folder, a call that reaches the saved API keys, and a
        // command that sends data off the machine are asked about in every mode, each time.
        let sends_out = tool.sends_out(&args);
        let reaches_out =
            sends_out || folders::removal_reaches_out(&tool.removals(&args), &self.cwd) || {
                let (paths, _) = self.reach(tool.as_ref(), &tool.approval(&args), &args);
                folders::touches_keys(&paths, eng.home())
                    || folders::command_touches_keys(
                        &tool.command_words(&args),
                        &self.cwd,
                        eng.home(),
                    )
            };
        let mut req = if mode == MODE_FULL_ACCESS {
            Request::default()
        } else {
            self.request(eng, tool.as_ref(), &args)
        };
        // In plan mode a command that only reads runs as a read does; any other is asked about as in `ask`.
        if mode == MODE_PLAN {
            if let Some(Approval::Commands(commands)) = &req.tool {
                if !commands.is_empty() && commands.iter().all(|c| command::read_only(c)) {
                    req.tool = None;
                }
            }
        }
        // A command that cannot be told apart while commands are refused is asked about, with nothing to remember.
        if undecided {
            req = self.request(eng, tool.as_ref(), &args);
        }
        let mut allowed = !reaches_out
            && !undecided
            && (mode == MODE_FULL_ACCESS || self.state.lock().await.allows(&c.name, &req, &rules));
        // In sandbox mode a command runs unasked, in the sandbox, and so does a change to a file inside the project
        // and a fetch when commands may reach the network too. The sandbox shuts writing, not reading, so a command
        // naming a place outside the project and the places the sandbox lets it write is asked about as in `ask`:
        // what it reads goes to the model provider. Allowed, it still runs in the sandbox. What every mode asks
        // about is still asked.
        let command = tool.kind() == ToolKind::Execute;
        let mut names_outside = false;
        if mode == MODE_SANDBOX && !allowed && !reaches_out && !undecided {
            // Every word a command may read is looked at, redirect targets and substitutions too, since a command
            // whose words do not say what it runs is not asked about here as it is in `ask`. A place named through a
            // variable is not asked about: the sandbox keeps the usual credential folders from being read however a
            // path is spelled, and asking at every `"$f"` would leave the mode little better than `ask`.
            let sandbox = self.sandbox(eng);
            let reach = folders::command_reach(&tool.command_words(&args), &self.cwd);
            let project = Folders::new(&self.cwd, eng.home());
            let command_inside = reach
                .paths
                .iter()
                .all(|p| project.contains(p) || sandbox.lets_write(p));
            // A file tool runs outside the sandbox, so it is held to what the sandbox would let a command write,
            // and kept out of git folders altogether: a command there is what commits need, a file tool is not.
            let (paths, _) = self.reach(tool.as_ref(), &tool.approval(&args), &args);
            let edit_inside = req.outside.is_empty()
                && !req.unknown
                && paths.iter().all(|p| {
                    sandbox.lets_write(p) && !p.components().any(|c| c.as_os_str() == ".git")
                });
            allowed = (command && command_inside)
                || (edit_inside && tool.kind() == ToolKind::Edit)
                || (tool.kind() == ToolKind::Fetch && eng.config.sandbox.network);
            names_outside = command && !allowed;
        }
        // A command the person was asked about for another reason and allowed runs as they saw it, outside it.
        let sandboxed = mode == MODE_SANDBOX && command && (allowed || names_outside);
        // A command sending data out is asked about where nothing else is, so the question says why in every mode.
        // In auto mode the reviewer may spare the question; what is asked about in every mode never goes to it.
        // Either way the question says why it is asked, since in this mode most calls are not.
        let mut why = sends_out
            .then(|| EVERY_MODE_SEND.to_string())
            .or_else(|| names_outside.then(|| SANDBOX_NAMES_OUTSIDE.to_string()));
        if !allowed && mode == MODE_AUTO && why.is_none() {
            if reaches_out {
                why = Some(EVERY_MODE_REACH.to_string());
            } else if undecided {
                why = Some(EVERY_MODE_UNDECIDED.to_string());
            } else {
                match self
                    .review(eng, tool.as_ref(), &c.name, &args, &req.outside, cancel)
                    .await
                {
                    Review::Allow => allowed = true,
                    Review::Ask(reason) => why = Some(reason),
                    Review::Cancelled => return Err(Box::new(ToolOutput::error(CANCELLED_RESULT))),
                }
            }
        }
        if !allowed {
            let offer = if reaches_out || undecided {
                None
            } else {
                Remember::offer(&req)
            };
            let refusal = if reaches_out || undecided {
                None
            } else {
                Remember::refusal(&c.name, &req)
            };
            let always = offer.as_ref().map(Remember::option_name);
            let never = refusal.as_ref().map(|r| format!("Never allow `{r}`"));
            match self
                .ask(
                    client,
                    tool.as_ref(),
                    c,
                    &args,
                    Kept { always, never, why },
                    cancel,
                )
                .await
            {
                Permission::Allow => {}
                Permission::AllowAlways => {
                    // A client may answer "always" where it was not offered; that is a single allow.
                    if let Some(offer) = offer {
                        let kept = offer.rules(&c.name);
                        self.state.lock().await.remember(&c.name, offer);
                        if let Err(e) =
                            crate::permissions::remember(eng.home(), &self.cwd, &kept, &[])
                        {
                            tracing::warn!("the answer is kept for this session only: {e:#}");
                        }
                    }
                }
                Permission::RejectAlways(reason) => {
                    if let Some(rule) = refusal {
                        if let Err(e) =
                            crate::permissions::remember(eng.home(), &self.cwd, &[], &[rule])
                        {
                            tracing::warn!("the refusal could not be kept: {e:#}");
                        }
                    }
                    return Err(Box::new(rejected(reason.as_deref())));
                }
                Permission::Reject(reason) => return Err(Box::new(rejected(reason.as_deref()))),
                Permission::Cancelled => return Err(Box::new(ToolOutput::error(CANCELLED_RESULT))),
            }
        }
        self.notify(
            client,
            SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                tool_call_id: c.call_id.clone(),
                status: Some(ToolCallStatus::InProgress),
                ..Default::default()
            }),
        );
        // The model the turn asks, resolved as the turn resolved it.
        let model_override = self.state.lock().await.model.clone();
        let pdf_input = crate::pictures::Takes::of(eng, model_override.as_deref()).pdfs;
        let model = eng
            .resolve(model_override.as_deref())
            .ok()
            .map(|(provider, model)| SessionModel {
                provider,
                model,
                session: Some(self.id.clone()),
            });
        // Decided as the request's tool list decided it, so a search goes where the tool was offered for.
        let search = codezal_tools::websearch::route(
            eng.config.web_search,
            eng.search_engine().as_ref(),
            model
                .as_ref()
                .map_or(codezal_providers::SearchSupport::None, |m| {
                    m.provider.search_support()
                }),
        );
        let ctx = ToolContext {
            cwd: self.cwd.clone(),
            cancel: cancel.child_token(),
            reaper: eng.reaper.clone(),
            env: eng.env.clone(),
            image_input: eng.config.image_input,
            pdf_input,
            jobs: self.jobs.clone(),
            model,
            sandbox: sandboxed.then(|| Arc::new(self.sandbox(eng))),
            search,
        };
        Ok(Ready { tool, args, ctx })
    }

    /// The sandbox this session's commands run in, in sandbox mode.
    pub(super) fn sandbox(&self, eng: &Engine) -> codezal_exec::Sandbox {
        codezal_exec::Sandbox::for_folder(
            &self.cwd,
            crate::prompt::user_home().as_deref(),
            eng.home(),
            &eng.config.sandbox.writable_roots,
            eng.config.sandbox.network,
        )
    }

    /// Asks whether a command the sandbox refused may run again outside it; true when it may.
    pub(super) async fn ask_outside_sandbox(
        &self,
        client: &Arc<dyn Client>,
        tool: &dyn Tool,
        c: &ToolCallItem,
        args: &Value,
        cancel: &CancellationToken,
    ) -> bool {
        let kept = Kept {
            always: None,
            never: None,
            why: Some(SANDBOX_REFUSED.to_string()),
        };
        matches!(
            self.ask(client, tool, c, args, kept, cancel).await,
            Permission::Allow | Permission::AllowAlways
        )
    }

    /// What this call needs allowed in the asking mode: the tool itself if it is asked about, and the places
    /// outside the working folder it reaches (the files a tool names, the paths in a command's arguments).
    fn request(&self, eng: &Engine, tool: &dyn Tool, args: &Value) -> Request {
        let inside = Folders::new(&self.cwd, eng.home());
        let approval = tool.approval(args);
        let (paths, unknown) = self.reach(tool, &approval, args);
        Request {
            tool: tool.needs_permission().then_some(approval),
            outside: paths.into_iter().filter(|p| !inside.contains(p)).collect(),
            unknown,
        }
    }

    /// The places a call names: the files a tool works on, or the paths in a command's arguments, with whether a
    /// command names one through a variable.
    fn reach(&self, tool: &dyn Tool, approval: &Approval, args: &Value) -> (Vec<PathBuf>, bool) {
        match approval {
            Approval::Commands(commands) => {
                let reach = folders::command_reach(commands, &self.cwd);
                (reach.paths, reach.unknown)
            }
            _ => (
                tool.locations(args, &self.cwd)
                    .iter()
                    .map(|l| folders::real(Path::new(&l.path)))
                    .collect(),
                false,
            ),
        }
    }

    async fn ask(
        &self,
        client: &Arc<dyn Client>,
        tool: &dyn Tool,
        c: &ToolCallItem,
        args: &Value,
        kept: Kept,
        cancel: &CancellationToken,
    ) -> Permission {
        let Kept { always, never, why } = kept;
        // The change an edit would make, so the question shows what is allowed.
        let content = tool.preview(args, &self.cwd).await.map(|d| {
            vec![ToolCallContent::Diff {
                path: d.path,
                old_text: d.old_text,
                new_text: d.new_text,
            }]
        });
        let req = RequestPermissionRequest {
            session_id: self.id.clone(),
            tool_call: ToolCallUpdate {
                tool_call_id: c.call_id.clone(),
                title: Some(tool.title(args)),
                kind: Some(tool.kind()),
                status: Some(ToolCallStatus::Pending),
                content,
                locations: Some(tool.locations(args, &self.cwd)).filter(|l| !l.is_empty()),
                raw_input: Some(args.clone()),
                meta: why.map(|w| json!({ "codezal": { "askReason": w } })),
                ..Default::default()
            },
            options: [
                Some(PermissionOption {
                    option_id: "allow".into(),
                    name: "Allow".into(),
                    kind: "allow_once".into(),
                }),
                always.map(|name| PermissionOption {
                    option_id: "allow-always".into(),
                    name,
                    kind: "allow_always".into(),
                }),
                Some(PermissionOption {
                    option_id: "reject".into(),
                    name: "Reject".into(),
                    kind: "reject_once".into(),
                }),
                never.map(|name| PermissionOption {
                    option_id: "reject-always".into(),
                    name,
                    kind: "reject_always".into(),
                }),
            ]
            .into_iter()
            .flatten()
            .collect(),
        };
        let resp = tokio::select! {
            r = client.request_permission(req) => r,
            _ = cancel.cancelled() => return Permission::Cancelled,
        };
        match resp {
            Ok(r) => {
                let reason = r.reject_reason().map(str::to_owned);
                match r.outcome {
                    PermissionOutcome::Selected { option_id } => match option_id.as_str() {
                        "allow" => Permission::Allow,
                        "allow-always" => Permission::AllowAlways,
                        "reject-always" => Permission::RejectAlways(reason),
                        _ => Permission::Reject(reason),
                    },
                    PermissionOutcome::Cancelled if cancel.is_cancelled() => Permission::Cancelled,
                    PermissionOutcome::Cancelled => Permission::Reject(reason),
                }
            }
            Err(e) => {
                tracing::warn!("permission request failed: {e}");
                Permission::Reject(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config::MODE_ASK;

    use super::*;

    #[test]
    fn a_review_turn_refuses_edits_but_not_reads_or_commands() {
        let registry = Registry::builtin();
        let refused = |mode: &str, read_only: bool, name: &str| {
            refused_by_turn(mode, read_only, registry.get(name).unwrap().as_ref(), name)
        };
        for name in ["edit", "write"] {
            let why = refused(MODE_FULL_ACCESS, true, name).unwrap();
            assert!(why.contains("review"), "{why}");
            assert!(refused(MODE_FULL_ACCESS, false, name).is_none());
            assert!(refused(MODE_ASK, false, name).is_none());
            // Plan mode says its own reason.
            assert!(refused(MODE_PLAN, true, name)
                .unwrap()
                .contains("Plan mode"));
        }
        for name in ["read", "bash", "update_plan"] {
            assert!(refused(MODE_ASK, true, name).is_none(), "{name}");
        }
    }

    fn none() -> crate::permissions::Rules {
        crate::permissions::Rules::default()
    }

    fn bash(command: &str) -> Request {
        Request {
            tool: Some(command::split(command).map_or(Approval::Once, Approval::Commands)),
            ..Default::default()
        }
    }

    fn tool() -> Request {
        Request {
            tool: Some(Approval::Tool),
            ..Default::default()
        }
    }

    #[test]
    fn always_on_a_command_allows_that_command_only() {
        let mut st = State::new(vec![], None, MODE_ASK.into());
        let offer = Remember::offer(&bash("git push origin main")).unwrap();
        assert_eq!(offer.option_name(), "Always allow `git push *`");
        st.remember("bash", offer);
        assert!(st.allows("bash", &bash("git push --force"), &none()));
        assert!(!st.allows("bash", &bash("git pull"), &none()));
        assert!(!st.allows("bash", &bash("git push && rm -rf x"), &none()));
        assert!(!st.allows("bash", &bash("git push $(rm -rf x)"), &none()));
        assert!(!st.always_allow.contains("bash"));
    }

    #[test]
    fn commands_it_cannot_read_are_never_remembered() {
        let mut st = State::new(vec![], None, MODE_ASK.into());
        assert_eq!(Remember::offer(&bash("sudo rm -rf /")), None);
        assert_eq!(Remember::offer(&bash("echo $(id)")), None);
        assert_eq!(Remember::offer(&bash("ls && sudo rm x")), None);
        st.remember(
            "bash",
            Remember::offer(&bash("cargo build && cargo test")).unwrap(),
        );
        assert!(st.allows("bash", &bash("cargo test -p x; cargo build"), &none()));
        assert!(!st.allows("bash", &bash("cargo build && sudo ls"), &none()));
    }

    #[test]
    fn always_on_a_fetch_allows_that_site_only() {
        let fetch = |site: &str| Request {
            tool: Some(Approval::Site(site.into())),
            ..Default::default()
        };
        let mut st = State::new(vec![], None, MODE_ASK.into());
        let offer = Remember::offer(&fetch("docs.rs")).unwrap();
        assert_eq!(offer.option_name(), "Always allow docs.rs");
        st.remember("web_fetch", offer);
        assert!(st.allows("web_fetch", &fetch("docs.rs"), &none()));
        assert!(!st.allows("web_fetch", &fetch("example.com"), &none()));
        assert!(!st.always_allow.contains("web_fetch"));
    }

    #[test]
    fn other_tools_are_remembered_whole() {
        let mut st = State::new(vec![], None, MODE_ASK.into());
        st.remember("edit", Remember::offer(&tool()).unwrap());
        assert!(st.allows("edit", &tool(), &none()));
        assert!(!st.allows("write", &tool(), &none()));
        let once = Request {
            tool: Some(Approval::Once),
            ..Default::default()
        };
        assert!(!st.allows("edit", &once, &none()));
        let empty = Request {
            tool: Some(Approval::Commands(vec![])),
            ..Default::default()
        };
        assert!(!st.allows("bash", &empty, &none()));
    }

    #[test]
    fn rules_kept_beyond_the_session_allow_as_answers_do() {
        let st = State::new(vec![], None, MODE_ASK.into());
        let rules = crate::permissions::Rules {
            allow: ["edit", "bash(cargo test *)", "web_fetch(docs.rs)"]
                .iter()
                .map(|t| crate::permissions::Rule::parse(t).unwrap())
                .collect(),
            deny: vec![],
        };
        assert!(st.allows("edit", &tool(), &rules));
        assert!(!st.allows("write", &tool(), &rules));
        assert!(st.allows("bash", &bash("cargo test -p x"), &rules));
        assert!(!st.allows("bash", &bash("cargo test && git push"), &rules));
        assert!(st.allows(
            "web_fetch",
            &Request {
                tool: Some(Approval::Site("docs.rs".into())),
                ..Default::default()
            },
            &rules
        ));
    }

    #[test]
    fn never_is_offered_for_one_tool_command_or_site() {
        let never = |tool: &str, req: &Request| Remember::refusal(tool, req).map(|r| r.to_string());
        assert_eq!(never("write", &tool()).as_deref(), Some("write"));
        assert_eq!(
            never("bash", &bash("git push origin main")).as_deref(),
            Some("bash(git push *)")
        );
        assert_eq!(never("bash", &bash("cargo build && git push")), None);
        let mut outside = bash("cat x");
        outside.outside = vec!["/elsewhere/x".into()];
        assert_eq!(never("bash", &outside), None);
        let kept = Remember::offer(&bash("git push origin"))
            .unwrap()
            .rules("bash");
        assert_eq!(kept[0].to_string(), "bash(git push *)");
    }

    #[test]
    fn reading_outside_is_asked_until_its_folder_is_allowed() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = folders::real(tmp.path()).join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let read = |file: &str| Request {
            tool: None,
            outside: vec![notes.join(file)],
            unknown: false,
        };
        let mut st = State::new(vec![], None, MODE_ASK.into());
        assert!(st.allows("read", &Request::default(), &none()));
        assert!(!st.allows("read", &read("a.md"), &none()));
        let offer = Remember::offer(&read("a.md")).unwrap();
        assert_eq!(offer.folders, [notes.as_path()]);
        assert!(offer.option_name().starts_with("Always allow files in "));
        st.remember("read", offer);
        assert!(st.allows("read", &read("b.md"), &none()));
        assert!(st.allows("grep", &read("sub/c.md"), &none()));
        // A command reaching the same folder still needs its own rule.
        let mut cat = bash("cat x");
        cat.outside = vec![notes.join("a.md")];
        assert!(!st.allows("bash", &cat, &none()));
        let offer = Remember::offer(&cat).unwrap();
        assert!(offer
            .option_name()
            .starts_with("Always allow `cat *`; also files in "));
        st.remember("bash", offer);
        assert!(st.allows("bash", &cat, &none()));
        cat.unknown = true;
        assert!(!st.allows("bash", &cat, &none()));
        assert_eq!(Remember::offer(&cat), None);
    }
}
