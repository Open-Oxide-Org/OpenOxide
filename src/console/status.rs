use laravel::console::{Console, command};

use crate::actions::system_update::{self, Mode};
use crate::models::{RESERVED_OWNER_EMAIL, Server, ServerStatus, User};
use crate::services::update::{current_version, store};

/// Show the installed release.
#[command("version")]
pub async fn version(console: &mut Console) {
    console.line(current_version());
}

/// Show the panel's release and health; exits 1 when the database cannot be read.
#[command("status")]
pub async fn status(console: &mut Console) -> u8 {
    let mode = if system_update::swarm_install() {
        "swarm"
    } else {
        match system_update::mode() {
            Some(Mode::Docker) => "docker",
            Some(Mode::Binary) => "binary",
            None => "unknown",
        }
    };
    let updating = store().is_held() || store().current().is_some_and(|run| !run.phase.is_finished());

    console.line(format!("Release:  {}", current_version()));
    console.line(format!("Install:  {mode}"));
    console.line(format!("Update:   {}", if updating { "in progress" } else { "none" }));
    match counts().await {
        Ok((users, online, servers)) => {
            console.line("Database: reachable");
            console.line(format!("Users:    {users}"));
            console.line(format!("Servers:  {online}/{servers} online"));
            0
        }
        Err(error) => {
            console.line("Database: unreachable");
            console.error(error.to_string());
            1
        }
    }
}

async fn counts() -> laravel::Result<(u64, u64, u64)> {
    let users = User::query()
        .filter(User::email.ne(RESERVED_OWNER_EMAIL))
        .count()
        .await?;
    let online = Server::query()
        .filter(Server::status.eq(ServerStatus::Online))
        .count()
        .await?;
    Ok((users, online, Server::query().count().await?))
}
