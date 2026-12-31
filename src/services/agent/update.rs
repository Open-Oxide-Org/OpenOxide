//! Upgrades a linked host: upload, verify, and swap the binary. The bytes go over the link, or over
//! SSH when the link is relayed or drops them; neither touches the token, identity or unit.

use std::time::Duration;

use agent_proto::rpc::UpdateHeader;
use agent_proto::transport::LinkPath;
use agent_proto::{Code, MAX_UPDATE_BYTES, Status};
use laravel::storage;
use os::ssh::RusshSession;

use super::AgentRegistry;
use crate::config::agent::Agent;
use crate::models::{
    AgentCommand, AgentCommandStatus, AgentRelease, Deployment, DeploymentStatus, Server, Service, SshKey,
};
use crate::services::server::host_trace::{HostRef, Op, Outcome, Reason, Trace, Transport};
use crate::services::ssh_agent;

/// How long a link upload may take before SSH takes over.
const LINK_UPLOAD_LIMIT: Duration = Duration::from_secs(120);

/// Whether this process holds a link to a host that can replace its own binary.
pub async fn available(server_id: u64) -> laravel::Result<bool> {
    Ok(laravel::resolve::<AgentRegistry>().await?.is_updatable(server_id))
}

/// Sends `release` to the host and waits for it to dial back running it. A host that does not has
/// its previous build restored by then, and the release is held for this server. A server without
/// usable SSH credentials only ever gets the build over its link.
pub async fn apply(server: &Server, release: &AgentRelease) -> Result<(), String> {
    let registry = laravel::resolve::<AgentRegistry>().await.map_err(|e| e.to_string())?;
    let client = registry.client(server.id).ok_or("The agent is not connected.")?;
    // The restart kills whatever the host is running. An older agent, and the SSH upload, do not
    // look for themselves.
    if busy(server.id).await.map_err(|e| e.to_string())? {
        return Err("The host is busy with a deployment or command; update it once that finishes.".into());
    }
    let binary = storage::disk(&release.disk)
        .map_err(|e| format!("Failed to open agent disk '{}': {e}", release.disk))?
        .get_with_limit(&release.storage_path, MAX_UPDATE_BYTES)
        .await
        .map_err(|e| format!("Failed to read the published openoxide-host binary: {e}"))?;
    let before = Server::query()
        .find_or_fail(server.id)
        .await
        .map_err(|e| e.to_string())?;

    let header = UpdateHeader {
        sha256: release.sha256.clone(),
        total_size: binary.len() as u64,
    };
    if client.path().is_some_and(|(path, _)| is_relayed(&path))
        && let Some(session) = ssh_session(server).await
    {
        return apply_over_ssh(&session, server, release, &binary, Reason::RelayUpload).await;
    }

    let upload = client.apply_update(header, &binary);
    let sent = match server.ssh_key_id {
        Some(_) => tokio::time::timeout(LINK_UPLOAD_LIMIT, upload)
            .await
            .unwrap_or_else(|_| Err(Status::deadline_exceeded("the upload timed out"))),
        None => upload.await,
    };
    if let Err(status) = sent {
        if lost_in_transit(&status)
            && let Some(session) = ssh_session(server).await
        {
            tracing::warn!(server_id = server.id, %status, "openoxide-host upload over the agent link failed");
            return apply_over_ssh(&session, server, release, &binary, Reason::UploadFailed).await;
        }
        return Err(format!("The host refused the update: {}", status.message()));
    }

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

async fn busy(server_id: u64) -> laravel::Result<bool> {
    let commanding = AgentCommand::query()
        .filter(
            AgentCommand::server_id.eq(server_id)
                & AgentCommand::status.is_in([
                    AgentCommandStatus::Sent,
                    AgentCommandStatus::Running,
                    AgentCommandStatus::Cancelling,
                ]),
        )
        .exists()
        .await?;
    if commanding {
        return Ok(true);
    }
    let services: Vec<u64> = Service::query()
        .filter(Service::server_id.eq(Some(server_id)))
        .get()
        .await?
        .into_iter()
        .map(|service| service.id)
        .collect();
    Deployment::query()
        .filter(Deployment::service_id.is_in(services) & Deployment::status.eq(DeploymentStatus::Running))
        .exists()
        .await
}

fn is_relayed(path: &LinkPath) -> bool {
    matches!(path, LinkPath::Relay(_))
}

/// Whether the bytes did not arrive, as opposed to a host that answered with a refusal.
fn lost_in_transit(status: &Status) -> bool {
    matches!(status.code(), Code::Unavailable | Code::DeadlineExceeded)
}

/// `None` when the server has no SSH credentials that work right now.
async fn ssh_session(server: &Server) -> Option<RusshSession> {
    let connected = async {
        let key = SshKey::find(server.ssh_key_id?).await.ok().flatten()?;
        Some(ssh_agent::connect(server, &key).await)
    };
    match connected.await? {
        Ok(session) => Some(session),
        Err(error) => {
            tracing::warn!(server_id = server.id, %error, "SSH is unavailable for the openoxide-host upload");
            None
        }
    }
}

async fn apply_over_ssh(
    session: &RusshSession,
    server: &Server,
    release: &AgentRelease,
    binary: &[u8],
    reason: Reason,
) -> Result<(), String> {
    tracing::info!(
        server_id = server.id,
        version = %release.version,
        reason = reason.as_str(),
        "uploading openoxide-host over SSH"
    );
    let host = HostRef { server_id: server.id };
    let mut trace = Trace::wire(Transport::SshFallback, Op::Task("UpdateAgent"), host).await;
    trace.set_reason(reason);
    let swapped = ssh_agent::swap_binary(session, server, release, binary).await;
    trace.finish(if swapped.is_ok() { Outcome::Ok } else { Outcome::Err });
    swapped
}

#[cfg(test)]
#[path = "update_test.rs"]
mod tests;
