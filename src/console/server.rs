use laravel::console::{Console, command};

use crate::models::Server;

/// List servers and their agents.
#[command("server:list")]
pub async fn list_servers(console: &mut Console) -> laravel::Result<()> {
    let servers = Server::query().order_by(Server::id.asc()).get().await?;

    console.table(
        ["ID", "Name", "Host", "Status", "Agent", "Version", "Last heartbeat"],
        servers.iter().map(|server| {
            [
                server.id.to_string(),
                server.name.clone(),
                server.host.clone(),
                format!("{:?}", server.status).to_lowercase(),
                format!("{:?}", server.agent_status).to_lowercase(),
                server.agent_version.clone().unwrap_or_else(|| "-".into()),
                server
                    .last_heartbeat_at
                    .map_or_else(|| "never".into(), |at| at.to_string()),
            ]
        }),
    );
    Ok(())
}
