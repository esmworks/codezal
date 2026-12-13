//! `codezal`: the terminal UI by default, `codezal acp` for ACP clients, `codezal exec` for one-shot runs.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::{Parser, Subcommand};

mod exec;
mod mcp;
mod update;

/// Tokio frees much of what one worker allocates on another, which glibc's malloc serialises on an arena lock.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Hidden subcommand that runs the process reaper (see codezal-exec).
const REAPER_COMMAND: &str = "__reaper";

#[derive(Parser)]
#[command(
    name = "codezal",
    version,
    about = "A coding agent for your terminal and for ACP clients"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Model for the terminal UI's session.
    #[arg(long, global = false)]
    model: Option<String>,
    /// Open a stored session in the terminal UI instead of starting a new one.
    #[arg(long, value_name = "SESSION_ID")]
    resume: Option<String>,
    /// Drive another ACP agent in the terminal UI: an entry of `agents` in the config file. Its own program does
    /// the work, so codezal's modes, guards and rewinding do not apply.
    #[arg(long, value_name = "NAME")]
    agent: Option<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Speak the Agent Client Protocol on stdin and stdout (for editors and other ACP clients).
    Acp,
    /// Run one prompt to completion and print the answer; the prompt is read from stdin when not given.
    Exec {
        /// Working directory for the session (default: the current directory).
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Model to use instead of the configured one.
        #[arg(long)]
        model: Option<String>,
        /// Ask before running commands and editing files; with no one to answer, such calls are declined.
        #[arg(long)]
        ask: bool,
        /// Print every event of the turn as a line of JSON on stdout (text, tool calls and their results, usage,
        /// and a last `done` line with the answer) instead of the answer.
        #[arg(long)]
        json: bool,
        /// Go on with the most recent session of the working directory.
        #[arg(long = "continue", short = 'c', conflicts_with = "resume")]
        continue_last: bool,
        /// Go on with this session.
        #[arg(long, value_name = "SESSION_ID")]
        resume: Option<String>,
        /// Also write the last answer to this file.
        #[arg(long, short = 'o', value_name = "FILE")]
        output_last_message: Option<PathBuf>,
        /// Work in a git worktree of its own on a new branch, kept when the work changed something and removed
        /// when it did not. Off unless asked, since a script expects its output where it ran.
        #[arg(long, conflicts_with_all = ["resume", "continue_last"])]
        worktree: bool,
        prompt: Vec<String>,
    },
    /// Add, list and remove MCP servers, and sign in to those that ask for it.
    Mcp {
        #[command(subcommand)]
        command: mcp::McpCommand,
    },
    /// Look for a newer codezal and install it the way this one was installed (npm, pnpm or bun).
    Update {
        /// Only say whether a newer one is out.
        #[arg(long)]
        check: bool,
    },
    /// What models cost, which codezal uses to tell what a session has cost.
    Prices {
        #[command(subcommand)]
        command: PricesCommand,
    },
    /// Codezal's memory for the front ends.
    #[command(hide = true)]
    Memory {
        #[command(subcommand)]
        command: MemoryCommand,
    },
}

#[derive(Subcommand)]
enum MemoryCommand {
    /// Print the memory part of another ACP agent's system prompt for a working folder; nothing when the memory
    /// is off. A front end hands it to the agent as a session opens, so every agent keeps the same notes.
    Prompt {
        #[arg(long)]
        cwd: PathBuf,
    },
    /// Serve the memory of a working folder as an MCP server on stdin and stdout, for an ACP agent that takes no
    /// text for its system prompt: its tools keep the same notes.
    Mcp {
        #[arg(long)]
        cwd: PathBuf,
    },
}

#[derive(Subcommand)]
enum PricesCommand {
    /// Fetch the prices anew from models.dev. codezal comes with a list; the fetched one is used in its place
    /// from the next start on. Nothing is fetched unless asked for here.
    Update {
        /// Where to read the list from: a URL or a file in models.dev's format.
        #[arg(long, default_value = codezal_core::prices::SOURCE)]
        from: String,
        /// Where to write it (default: prices.json in codezal's home).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("CODEZAL_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    // stdout carries the protocol; logs always go to stderr.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
}

fn start_reaper() -> Option<Arc<codezal_exec::Reaper>> {
    let exe = std::env::current_exe().ok()?;
    match codezal_exec::Reaper::start(&exe, &[REAPER_COMMAND]) {
        Ok(r) => Some(Arc::new(r)),
        Err(e) => {
            tracing::warn!("cannot start the process reaper ({e}); commands may outlive codezal if it is killed");
            None
        }
    }
}

fn engine(home: PathBuf) -> Result<Arc<codezal_core::Engine>> {
    let config = codezal_core::Config::load(&home)?;
    codezal_core::Engine::new(config, start_reaper())
}

async fn run_acp() -> Result<()> {
    let engine = engine(codezal_store::default_home())?;
    let stop = stop_requested()?;
    // serve runs as its own task so that on a stop request the turns are cancelled, not dropped: a cancelled
    // turn stops its command and writes its results before codezal exits.
    let mut server = tokio::spawn(codezal_core::server::serve(
        engine.clone(),
        tokio::io::stdin(),
        tokio::io::stdout(),
    ));
    tokio::select! {
        _ = &mut server => {}
        _ = stop => {}
    }
    // Also when stdin closed, which is how the client asks for a stop where there are no signals.
    engine.cancel_all();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while engine.all_sessions().iter().any(|s| s.is_running())
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    if let Some(r) = &engine.reaper {
        r.shutdown();
    }
    Ok(())
}

/// Resolves when codezal is asked to stop: SIGTERM on Unix; Ctrl-C, Ctrl-Break or the console closing on
/// Windows. The handlers are installed before this returns, so no request is missed.
#[cfg(unix)]
fn stop_requested() -> Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    Ok(async move {
        term.recv().await;
    })
}

#[cfg(windows)]
fn stop_requested() -> Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};
    let (mut c, mut b, mut close) = (ctrl_c()?, ctrl_break()?, ctrl_close()?);
    Ok(async move {
        tokio::select! {
            _ = c.recv() => {}
            _ = b.recv() => {}
            _ = close.recv() => {}
        }
    })
}

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some(REAPER_COMMAND) {
        codezal_exec::reaper_main();
    }
    let cli = Cli::parse();
    // The terminal UI owns the screen, so it logs nothing itself; its agent's log goes to a file.
    if cli.command.is_some() {
        init_logging();
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = rt.block_on(async {
        match cli.command {
            Some(Command::Acp) => run_acp().await,
            Some(Command::Exec {
                cwd,
                model,
                ask,
                json,
                continue_last,
                resume,
                output_last_message,
                worktree,
                prompt,
            }) => {
                exec::run(exec::Options {
                    cwd,
                    model,
                    ask,
                    json,
                    continue_last,
                    resume,
                    output_last_message,
                    worktree,
                    prompt,
                })
                .await
            }
            Some(Command::Mcp { command }) => mcp::run(command).await,
            Some(Command::Memory {
                command: MemoryCommand::Prompt { cwd },
            }) => {
                let home = codezal_store::default_home();
                if codezal_core::Config::load(&home)?.memory {
                    print!("{}", codezal_core::memory::shared_section(&home, &cwd));
                }
                Ok(())
            }
            Some(Command::Memory {
                command: MemoryCommand::Mcp { cwd },
            }) => {
                let home = codezal_store::default_home();
                let on = codezal_core::Config::load(&home)?.memory;
                let server = codezal_core::memory_mcp::Server::new(&home, &cwd, on);
                tokio::task::block_in_place(|| {
                    server.serve(std::io::stdin().lock(), std::io::stdout().lock())
                })?;
                Ok(())
            }
            Some(Command::Update { check }) => update::run(check).await,
            Some(Command::Prices {
                command: PricesCommand::Update { from, out },
            }) => {
                let out = out.unwrap_or_else(|| {
                    codezal_store::default_home().join(codezal_core::prices::FILE)
                });
                let done = codezal_core::prices::update(&from, &out).await?;
                println!(
                    "Prices of {} models written to {}.",
                    done.models,
                    done.path.display()
                );
                Ok(())
            }
            None => {
                let home = codezal_store::default_home();
                // The agent reads the same file; a mistake in it is shown here, not only in the agent's log.
                let config = codezal_core::Config::load(&home)?;
                let cwd = std::env::current_dir()?;
                let own = codezal_client::Launch::codezal(std::env::current_exe()?);
                // The agent picked last in `/providers`, unless the command line asks for another or for Codezal's
                // own (a model of its providers, a session of its own). One that is gone from the config is dropped.
                let remembered =
                    (cli.agent.is_none() && cli.model.is_none() && cli.resume.is_none())
                        .then(|| codezal_core::config::last_agent(&home))
                        .flatten()
                        .and_then(|name| codezal_client::Launch::named(&config.agents, &name).ok());
                let agent = match (&cli.agent, &remembered) {
                    (Some(name), _) => codezal_client::Launch::named(&config.agents, name)
                        .map_err(anyhow::Error::msg)?,
                    (None, Some(launch)) => launch.clone(),
                    (None, None) => own.clone(),
                };
                // Another agent starts its own MCP servers; the project's `.mcp.json` is Codezal's to ask about.
                if agent.is_codezal() {
                    ask_about_project_mcp(&home, &cwd)?;
                }
                codezal_tui::run(codezal_tui::Options {
                    log: codezal_tui::agent_log(&home, &agent),
                    agent,
                    own,
                    agents: config.agents.clone(),
                    cwd,
                    model: cli.model,
                    resume: cli.resume,
                    newer: config.check_for_updates.then(|| {
                        let (home, install) = (home.clone(), config.auto_update);
                        std::sync::Arc::new(move || -> codezal_tui::NewerFuture {
                            let home = home.clone();
                            Box::pin(async move {
                                codezal_core::update::look(&home, install)
                                    .await
                                    .map(tui_update)
                            })
                        }) as _
                    }),
                    update_now: {
                        let home = home.clone();
                        std::sync::Arc::new(move || {
                            let home = home.clone();
                            Box::pin(async move {
                                codezal_core::update::update_now(&home)
                                    .await
                                    .map(tui_update)
                                    .map_err(|e| format!("{e:#}"))
                            }) as _
                        })
                    },
                    remembered: remembered.is_some(),
                    remember: {
                        let home = home.clone();
                        std::sync::Arc::new(move |name: Option<&str>| {
                            codezal_core::config::save_last_agent(&home, name)
                        })
                    },
                    home,
                    tui: config.tui,
                })
                .await
            }
        }
    });
    // Blocking reads of stdin can keep runtime threads alive; do not wait for them.
    rt.shutdown_timeout(std::time::Duration::from_millis(500));
    result
}

/// The terminal UI's word for what looking for a newer release came to; it does not depend on the agent's crate.
fn tui_update(found: codezal_core::update::Found) -> codezal_tui::Update {
    use codezal_core::update::Found;
    match found {
        Found::Latest => codezal_tui::Update::Latest,
        Found::Out { version, how } => codezal_tui::Update::Out { version, how },
        Found::Installed(v) => codezal_tui::Update::Installed(v),
        Found::Failed { version, why } => codezal_tui::Update::Failed { version, why },
    }
}

/// Asks, before the screen is taken over, whether the project's `.mcp.json` may start its servers, when it has
/// not been answered for the file as it is now. A plain question on the terminal is enough for something asked
/// once per file, and the answer is kept, so the agent only reads it.
fn ask_about_project_mcp(home: &std::path::Path, cwd: &std::path::Path) -> Result<()> {
    use std::io::{BufRead, IsTerminal, Write};
    let Some(project) = codezal_core::project_mcp::pending(cwd, home) else {
        return Ok(());
    };
    if !std::io::stdin().is_terminal() {
        return Ok(());
    }
    let mut out = std::io::stdout();
    writeln!(
        out,
        "{} asks to start these MCP servers, which run as programs on this computer:",
        project.path.display()
    )?;
    for line in project.describe() {
        writeln!(out, "  {line}")?;
    }
    write!(
        out,
        "Start them whenever codezal works in this project? [y/N] "
    )?;
    out.flush()?;
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer)? == 0 {
        // No answer at all (the input closed): ask again next time.
        return Ok(());
    }
    let trusted = matches!(answer.trim().to_lowercase().as_str(), "y" | "yes");
    codezal_core::project_mcp::decide(home, &project, trusted)?;
    if !trusted {
        writeln!(
            out,
            "Left out. Changing {} asks again.",
            project.path.display()
        )?;
    }
    Ok(())
}
