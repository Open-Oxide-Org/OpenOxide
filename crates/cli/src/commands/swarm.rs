use serde_json::Value;

use super::{Session, servers};
use crate::args::SwarmCommand;
use crate::error::{Error, Result};
use crate::output::{self, column};

pub async fn run(session: &Session, command: SwarmCommand) -> Result<()> {
    let SwarmCommand::Status(on) = command;
    let id = servers::resolve(&session.client, &on.server).await?;
    let answer = session.client.get(&format!("/v1/servers/{id}/swarm"), &[]).await?;
    let snapshot = &answer["snapshot"];
    let overview = &snapshot["overview"];
    if session.json {
        output::json(&answer);
    }

    if snapshot.is_null() {
        eprintln!("The panel is reading this Swarm for the first time; run this again shortly.");
        return Ok(());
    }
    if let Some(problem) = snapshot["error"].as_str() {
        if overview.is_null() {
            return Err(Error::general(problem));
        }
        eprintln!("warning: the latest read failed: {problem}");
    }
    if session.json {
        return Ok(());
    }

    output::item(false, &overview["status"]);
    output::line(&format!("synced_at: {}", snapshot["synced_at"].as_str().unwrap_or("-")));
    if snapshot["manager_reachable"].as_bool() == Some(false) {
        eprintln!("warning: no manager of this Swarm answers.");
    }
    if let Some(problem) = overview["nodes_error"].as_str() {
        eprintln!("warning: the nodes could not be listed: {problem}");
    }
    let nodes: Vec<Value> = overview["nodes"].as_array().cloned().unwrap_or_default();
    if !nodes.is_empty() {
        output::line("");
        output::list(
            false,
            nodes,
            &[
                column("HOSTNAME", "/hostname"),
                column("ROLE", "/role"),
                column("STATUS", "/status"),
                column("AVAILABILITY", "/availability"),
                column("LEADER", "/leader"),
                column("ADDRESS", "/addr"),
                column("ENGINE", "/engine_version"),
            ],
        );
    }
    Ok(())
}
