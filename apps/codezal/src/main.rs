//! `codezal`: the terminal UI by default, `codezal acp` for ACP clients, `codezal exec` for one-shot runs.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::{Parser, Subcommand};

mod exec;

/// Hidden subcommand that runs the process reaper (see codezal-exec).
const REAPER_COMMAND: &str = "__reaper";

#[derive(Parser)]
#[command(name = "codezal", version, about = "A coding agent for your terminal and for ACP clients")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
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
        prompt: Vec<String>,
    },
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("CODEZAL_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    // stdout carries the protocol; logs always go to stderr.
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_ansi(false).init();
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
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = codezal_core::server::serve(engine.clone(), tokio::io::stdin(), tokio::io::stdout()) => {}
        _ = term.recv() => {
            // Stop turns (and with them their commands) and give them a moment to write their history.
            engine.cancel_all();
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }
    if let Some(r) = &engine.reaper {
        r.shutdown();
    }
    Ok(())
}

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some(REAPER_COMMAND) {
        codezal_exec::reaper_main();
    }
    let cli = Cli::parse();
    init_logging();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let result = rt.block_on(async {
        match cli.command {
            Some(Command::Acp) => run_acp().await,
            Some(Command::Exec { cwd, model, ask, prompt }) => exec::run(cwd, model, ask, prompt).await,
            None => {
                eprintln!("the terminal UI is not built yet; use `codezal acp`");
                Ok(())
            }
        }
    });
    // Blocking reads of stdin can keep runtime threads alive; do not wait for them.
    rt.shutdown_timeout(std::time::Duration::from_millis(500));
    result
}
