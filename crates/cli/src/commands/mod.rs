mod auth;
mod backups;
mod deploy;
mod docker;
mod domains;
mod env;
mod logs;
mod panel;
mod projects;
mod servers;
mod services;
mod swarm;
mod wait;

use std::io::{BufRead, IsTerminal, Write};

use crate::args::{Cli, Command};
use crate::client::Client;
use crate::config::Config;
use crate::error::{Error, Exit, Result};

/// What a command needs to talk to the panel and report back.
pub struct Session {
    pub client: Client,
    pub json: bool,
}

/// The exit code of a command that ran; only `panel` passes on one of its own.
pub async fn run(cli: Cli) -> Result<u8> {
    let json = cli.json;
    let context = cli.context.as_deref();
    match cli.command {
        Command::Login { url, token_stdin, name } => auth::login(json, context, url, token_stdin, name).await?,
        Command::Logout => auth::logout(json, context)?,
        Command::Context(command) => auth::context(json, command)?,
        Command::Status => auth::status(json, context).await?,
        Command::Panel { args } => return panel::run(&args),
        Command::ResetPassword { args } => return panel::legacy("reset-password", &args),
        Command::UserResetPassword { args } => return panel::legacy("user:reset-password", &args),
        Command::UserList { args } => return panel::legacy("user:list", &args),
        Command::ServerList { args } => return panel::legacy("server:list", &args),
        Command::Whoami => auth::whoami(&session(json, context)?).await?,
        Command::Projects(command) => projects::run(&session(json, context)?, command).await?,
        Command::Services(command) => services::run(&session(json, context)?, command).await?,
        Command::Deploy {
            service,
            request_id,
            wait,
        } => deploy::deploy(&session(json, context)?, &service, request_id, &wait).await?,
        Command::Deployments(command) => deploy::run(&session(json, context)?, command).await?,
        Command::Logs {
            service,
            deployment,
            follow,
            container,
            replica,
        } => {
            let session = session(json, context)?;
            match (deployment, service) {
                (Some(id), _) => logs::deployment(&session, id, follow).await?,
                (None, Some(service)) => logs::service(&session, &service, follow, container, replica).await?,
                (None, None) => return Err(Error::usage("Name a service or pass --deployment.")),
            }
        }
        Command::Env(command) => env::run(&session(json, context)?, command).await?,
        Command::Domains(command) => domains::run(&session(json, context)?, command).await?,
        Command::Servers(command) => servers::run(&session(json, context)?, command).await?,
        Command::Backups(command) => backups::run(&session(json, context)?, command).await?,
        Command::Docker(command) => docker::run(&session(json, context)?, command).await?,
        Command::Swarm(command) => swarm::run(&session(json, context)?, command).await?,
    }
    Ok(0)
}

fn session(json: bool, context: Option<&str>) -> Result<Session> {
    let target = Config::load()?.target(context)?;
    let Some(token) = target.token else {
        return Err(Error::new(
            Exit::Auth,
            format!(
                "No token for {}. Run `openoxide login` or set OPENOXIDE_TOKEN.",
                target.url
            ),
        ));
    };
    Ok(Session {
        client: Client::new(&target.url, Some(token))?,
        json,
    })
}

/// Asks before something that cannot be undone. Without a terminal only `--yes` goes ahead.
fn confirm(yes: bool, what: &str) -> Result<()> {
    if yes {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err(Error::usage(format!("Pass --yes to {what} without a terminal.")));
    }
    eprint!("Really {what}? [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => Err(Error::general("Cancelled.")),
    }
}
