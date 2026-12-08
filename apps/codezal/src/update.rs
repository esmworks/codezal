//! `codezal update`: looks for a newer release and installs it the way this codezal was installed.

use anyhow::{bail, Context, Result};
use codezal_core::update::{self, Installed, VERSION};

pub async fn run(check_only: bool) -> Result<()> {
    let latest = update::check_now()
        .await
        .context("cannot find the latest version")?;
    if !update::is_newer(&latest, VERSION) {
        println!("codezal {VERSION} is the latest.");
        return Ok(());
    }
    println!("codezal {latest} is out; this is {VERSION}.");
    if check_only {
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let installed = Installed::of(&exe);
    let Some(command) = installed.command() else {
        bail!(
            "this codezal ({}) was not installed from npm, so update it the way it was installed; from a clone of \
             the source: git pull, then cargo install --path apps/codezal",
            exe.display()
        );
    };
    let shown = command.join(" ");
    if cfg!(windows) {
        // Windows does not let a running program be written over, and this one is running.
        println!("Close every codezal, then run: {shown}");
        return Ok(());
    }
    let Some((program, args)) = command.split_first() else {
        bail!("there is no command to run");
    };
    println!("Running: {shown}");
    let status = std::process::Command::new(program).args(args).status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => bail!("{shown} ended with {s}; run it yourself to see why"),
        Err(e) => bail!("cannot run {}: {e}; run {shown} yourself", program),
    }
    // The new program is in the same place; it says which version it is.
    let now = update::version_of(&exe).await;
    if now.ends_with(&latest) {
        println!(
            "Updated: {now}. Sessions open now go on with {VERSION} until they are started again."
        );
    } else {
        println!(
            "{shown} finished, but {} says `{now}`; the package may be installed elsewhere than this codezal",
            exe.display()
        );
    }
    Ok(())
}
