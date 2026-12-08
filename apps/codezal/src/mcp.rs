//! `codezal mcp`: add, list and remove MCP servers, and sign in to those that want it.

use std::path::Path;

use anyhow::{bail, Result};
use clap::Subcommand;
use serde_json::{json, Map, Value};

#[derive(Subcommand)]
pub enum McpCommand {
    /// Add a server to every session: a program to start (after `--`) or an HTTP endpoint (`--url`). It is kept in
    /// mcp.json in codezal's home, apart from config.json; `${VAR}` in a value is filled in from the environment
    /// when a session starts.
    Add {
        name: String,
        /// The server's streamable HTTP endpoint, in place of a program.
        #[arg(long)]
        url: Option<String>,
        /// A variable for the program, as NAME=VALUE; repeat for more.
        #[arg(long = "env", value_name = "NAME=VALUE")]
        env: Vec<String>,
        /// A header for the endpoint, as "Name: value"; repeat for more.
        #[arg(long = "header", value_name = "NAME: VALUE")]
        headers: Vec<String>,
        /// The folder to start the program in, relative to the session's.
        #[arg(long)]
        cwd: Option<String>,
        /// Replace a server of the same name added before.
        #[arg(long)]
        force: bool,
        /// The program and its arguments.
        #[arg(last = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// List the servers a session in this folder could use, and where each is named. Values of variables and
    /// headers are not shown.
    List,
    /// Remove a server added with `codezal mcp add`.
    Remove { name: String },
    /// Sign in to an HTTP server that asks for it, in the browser; the token is kept in mcp-auth.json in
    /// codezal's home, and sessions use and renew it.
    Login { name: String },
    /// Forget the sign-in to a server.
    Logout { name: String },
}

pub async fn run(command: McpCommand) -> Result<()> {
    let home = codezal_store::default_home();
    match command {
        McpCommand::Add {
            name,
            url,
            env,
            headers,
            cwd,
            force,
            command,
        } => {
            let entry = entry(url, &env, &headers, cwd, &command)?;
            codezal_core::mcp_file::add(&home, &name, entry, force)?;
            println!(
                "Added `{name}` to {}; new sessions start it.",
                codezal_core::mcp_file::path(&home).display()
            );
            Ok(())
        }
        McpCommand::List => {
            list(&home, &std::env::current_dir()?);
            Ok(())
        }
        McpCommand::Remove { name } => {
            if codezal_core::mcp_file::remove(&home, &name)? {
                println!("Removed `{name}`.");
                Ok(())
            } else {
                bail!(
                    "`{name}` was not added with `codezal mcp add`; a server in config.json or .mcp.json is \
                     removed there"
                )
            }
        }
        McpCommand::Login { name } => {
            let config = codezal_core::Config::load(&home)?;
            codezal_core::mcp_auth::login(&home, &config, &name).await
        }
        McpCommand::Logout { name } => {
            if codezal_core::mcp_auth::logout(&home, &name)? {
                println!("Signed out of `{name}`.");
            } else {
                println!("`{name}` had no sign-in kept.");
            }
            Ok(())
        }
    }
}

/// The `mcpServers` entry the flags describe.
fn entry(
    url: Option<String>,
    env: &[String],
    headers: &[String],
    cwd: Option<String>,
    command: &[String],
) -> Result<Value> {
    let pairs = |items: &[String], sep: char, what: &str| -> Result<Map<String, Value>> {
        items
            .iter()
            .map(|item| match item.split_once(sep) {
                Some((k, v)) if !k.trim().is_empty() => {
                    Ok((k.trim().to_string(), Value::String(v.trim().to_string())))
                }
                _ => bail!("{what} `{item}` needs a name, then `{sep}`, then its value"),
            })
            .collect()
    };
    match (url, command.split_first()) {
        (Some(_), Some(_)) => bail!("give a program after `--` or a --url, not both"),
        (None, None) => bail!(
            "give the program after `--` (codezal mcp add <name> -- <command> [args]) or a --url"
        ),
        (Some(url), None) => {
            if !env.is_empty() || cwd.is_some() {
                bail!("--env and --cwd are for a program; an endpoint takes --header");
            }
            let mut v = Map::new();
            v.insert("url".to_string(), json!(url));
            if !headers.is_empty() {
                v.insert(
                    "headers".to_string(),
                    Value::Object(pairs(headers, ':', "header")?),
                );
            }
            Ok(Value::Object(v))
        }
        (None, Some((program, args))) => {
            if !headers.is_empty() {
                bail!("--header is for an endpoint; a program takes --env");
            }
            let mut v = Map::new();
            v.insert("command".to_string(), json!(program));
            if !args.is_empty() {
                v.insert("args".to_string(), json!(args));
            }
            if !env.is_empty() {
                v.insert(
                    "env".to_string(),
                    Value::Object(pairs(env, '=', "variable")?),
                );
            }
            if let Some(cwd) = cwd {
                v.insert("cwd".to_string(), json!(cwd));
            }
            Ok(Value::Object(v))
        }
    }
}

fn list(home: &Path, cwd: &Path) {
    let listed = codezal_core::mcp_file::list(home, cwd);
    if listed.is_empty() {
        println!("No MCP servers. Add one with: codezal mcp add <name> -- <command> [args]");
        return;
    }
    let signed_in = codezal_core::mcp_auth::signed_in(home);
    for l in listed {
        let mut line = format!("{}  {}", l.name, l.what);
        if signed_in.contains(&l.name) {
            line.push_str("  (signed in)");
        }
        println!("{line}");
        println!("    from {}", l.from);
        if !l.secrets.is_empty() {
            println!("    sets {} (values not shown)", l.secrets.join(", "));
        }
        if let Some(why) = l.not_used {
            println!("    not used: {why}");
        }
    }
}
