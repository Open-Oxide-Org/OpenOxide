//! Upgrades a host over its own tunnel: upload, verify, and let the host swap the binary. No SSH.

use agent_grpc::v1::{UpdateHeader, UpdateMessage, update_message};
use agent_grpc::{MAX_CHUNK_BYTES, MAX_UPDATE_BYTES};
use laravel::storage;

use super::AgentRegistry;
use crate::config::agent::Agent;
use crate::models::{AgentRelease, Server};
use crate::services::ssh_agent;

/// Whether this process holds a link to a host that can replace its own binary.
pub async fn available(server_id: u64) -> laravel::Result<bool> {
    Ok(laravel::resolve::<AgentRegistry>().await?.is_updatable(server_id))
}

/// Sends `release` to the host and waits for it to dial back running it. A host that does not has
/// restored its previous build by then, and the release is held for this server.
pub async fn apply(server: &Server, release: &AgentRelease) -> Result<(), String> {
    let registry = laravel::resolve::<AgentRegistry>().await.map_err(|e| e.to_string())?;
    let mut client = registry.grpc_client(server.id).ok_or("The agent is not connected.")?;
    let binary = storage::disk(&release.disk)
        .map_err(|e| format!("Failed to open agent disk '{}': {e}", release.disk))?
        .get_with_limit(&release.storage_path, MAX_UPDATE_BYTES)
        .await
        .map_err(|e| format!("Failed to read the published openoxide-host binary: {e}"))?;
    let before = Server::query()
        .find_or_fail(server.id)
        .await
        .map_err(|e| e.to_string())?;

    let header = UpdateMessage {
        message: Some(update_message::Message::Header(UpdateHeader {
            sha256: release.sha256.clone(),
            total_size: binary.len() as u64,
        })),
    };
    let chunks: Vec<UpdateMessage> = binary
        .chunks(MAX_CHUNK_BYTES)
        .map(|part| UpdateMessage {
            message: Some(update_message::Message::Data(part.to_vec())),
        })
        .collect();
    client
        .apply_update(futures_util::stream::iter(std::iter::once(header).chain(chunks)))
        .await
        .map_err(|status| format!("The host refused the update: {}", status.message()))?;

    // Twice the usual wait: the host takes up to `DIAL_BACK` before it gives the new build up.
    let wait = *laravel::config().section::<Agent>().recovery_wait * 2;
    if super::wait_for_release(server.id, before.agent_connected_at, release, wait).await {
        return ssh_agent::hold(server, None).await;
    }
    ssh_agent::hold(server, Some(release.version.clone())).await?;
    Err(format!(
        "openoxide-host {} did not reconnect within {}s; the host restores its previous build.",
        release.version,
        wait.as_secs()
    ))
}
