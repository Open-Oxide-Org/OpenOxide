use serde_json::Value;

use super::{Session, projects, wait};
use crate::args::ServerCommand;
use crate::client::{Client, Retry};
use crate::error::Result;
use crate::output::{self, column};

pub async fn run(session: &Session, command: ServerCommand) -> Result<()> {
    let client = &session.client;
    match command {
        ServerCommand::List => {
            let servers = client.list("/v1/servers", &[]).await?;
            output::list(
                session.json,
                servers,
                &[
                    column("ID", "/id"),
                    column("NAME", "/config/name"),
                    column("HOST", "/config/host"),
                    column("STATUS", "/runtime/status"),
                    column("AGENT", "/runtime/agent_status"),
                    column("DOCKER", "/runtime/docker_version"),
                    column("SWARM", "/runtime/swarm_role"),
                ],
            );
        }
        ServerCommand::Get { server } => {
            let id = resolve(client, &server).await?;
            let server = client.get(&format!("/v1/servers/{id}"), &[]).await?;
            output::item(session.json, &server);
        }
        ServerCommand::Setup { server, wait: options } => {
            let id = resolve(client, &server).await?;
            let path = format!("/v1/servers/{id}/setup");
            // A retry after the run ended would start another one.
            let setup = client.post(&path, None, Retry::Never).await?;
            wait::finish(session, setup, &options, "server setup", async || {
                client.get(&path, &[]).await.map(Some::<Value>)
            })
            .await?;
        }
    }
    Ok(())
}

/// The id of a server named by id or name.
pub async fn resolve(client: &Client, reference: &str) -> Result<u64> {
    if let Ok(id) = reference.parse() {
        return Ok(id);
    }
    let servers = client.list("/v1/servers", &[]).await?;
    let matches = servers
        .iter()
        .filter(|server| server["config"]["name"].as_str() == Some(reference));
    projects::only(matches, "server", reference)
}
