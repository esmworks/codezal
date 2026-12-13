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
    /// codezal's home, and sessions use and renew it. A server that does not let codezal register itself takes an
    /// OAuth app of yours (`--client-id`), registered there with the redirect address this prints; it is kept in
    /// mcp-clients.json for the next sign-in. Its secret, if it has one, is asked for here, or read from
    /// CODEZAL_MCP_CLIENT_SECRET.
    Login {
        name: String,
        /// The client id of your OAuth app for the server.
        #[arg(long)]
        client_id: Option<String>,
        /// What to ask the server for, in place of everything it offers (your app may be given less).
        #[arg(long)]
        scope: Option<String>,
        /// The host of the app's redirect address: 127.0.0.1 (the default) or localhost.
        #[arg(long)]
        host: Option<String>,
        /// The port of the app's redirect address, in place of the default one.
        #[arg(long)]
        port: Option<u16>,
    },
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
                codezal_core::mcp_clients::remove(&home, &name)?;
                codezal_core::mcp_auth::logout(&home, &name)?;
                println!("Removed `{name}`.");
                Ok(())
            } else {
                bail!(
                    "`{name}` was not added with `codezal mcp add`; a server in config.json or .mcp.json is \
                     removed there"
                )
            }
        }
        McpCommand::Login {
            name,
            client_id,
            scope,
            host,
            port,
        } => {
            let app = own_app(&home, &name, client_id, scope, host, port)?;
            let config = codezal_core::Config::load(&home)?;
            codezal_core::mcp_auth::login(&home, &config, &name, app).await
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

/// The OAuth app the flags give for `name`, or the one kept with its scope, host or port changed; none when the
/// flags say nothing of one. Signing in keeps it, once the server is found.
fn own_app(
    home: &Path,
    name: &str,
    client_id: Option<String>,
    scope: Option<String>,
    host: Option<String>,
    port: Option<u16>,
) -> Result<Option<codezal_core::mcp_clients::Client>> {
    use codezal_core::mcp_clients::{self, Client};
    let app = match client_id {
        Some(client_id) => Client {
            url: None,
            client_id,
            client_secret: client_secret()?,
            scope,
            host,
            port,
        },
        None if scope.is_none() && host.is_none() && port.is_none() => return Ok(None),
        None => {
            let Some(mut app) = mcp_clients::get(home, name) else {
                bail!("--scope, --host and --port are for an OAuth app of yours; give its --client-id");
            };
            app.scope = scope.or(app.scope);
            app.host = host.or(app.host);
            app.port = port.or(app.port);
            app
        }
    };
    app.checked().map(Some)
}

/// The secret of the person's app: from CODEZAL_MCP_CLIENT_SECRET, else asked for on the terminal, where an empty
/// answer means the app has none.
fn client_secret() -> Result<Option<String>> {
    use std::io::{BufRead, IsTerminal, Write};
    if let Ok(secret) = std::env::var("CODEZAL_MCP_CLIENT_SECRET") {
        return Ok(Some(secret).filter(|s| !s.trim().is_empty()));
    }
    if !std::io::stdin().is_terminal() {
        return Ok(None);
    }
    let mut out = std::io::stderr();
    write!(out, "The app's client secret (Enter if it has none): ")?;
    out.flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(Some(answer.trim().to_string()).filter(|s| !s.is_empty()))
}

fn list(home: &Path, cwd: &Path) {
    let listed = codezal_core::mcp_file::list(home, cwd);
    if listed.is_empty() {
        println!("No MCP servers. Add one with: codezal mcp add <name> -- <command> [args]");
        return;
    }
    let signed_in = codezal_core::mcp_auth::signed_in(home);
    let own_apps = codezal_core::mcp_clients::named(home);
    for l in listed {
        let mut line = format!("{}  {}", l.name, l.what);
        if signed_in.contains(&l.name) {
            line.push_str("  (signed in)");
        }
        if own_apps.contains(&l.name) {
            line.push_str("  (your OAuth app)");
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
