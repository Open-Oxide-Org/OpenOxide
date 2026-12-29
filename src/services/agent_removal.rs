//! Best-effort removal of `openoxide-host` from a server whose record is being deleted.

use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use crate::config::servers::Servers;
use crate::models::{AgentStatus, Server, SshKey};
use crate::services::ssh_agent;

/// Deleting an offline or destroyed VPS must not hang the request.
const TIMEOUT: Duration = Duration::from_secs(20);

pub enum AgentCleanup {
    Uninstalled,
    SkippedNoAgent,
    SkippedLocal,
    SkippedNoSshKey,
    /// Nothing is sent to a host that is known to be down.
    SkippedOffline,
    /// Another server record reaches the same machine and still needs the host.
    SkippedSharedHost,
    Failed(String),
}

impl fmt::Display for AgentCleanup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uninstalled => f.write_str("uninstalled"),
            Self::SkippedNoAgent => f.write_str("skipped_no_agent"),
            Self::SkippedLocal => f.write_str("skipped_local"),
            Self::SkippedNoSshKey => f.write_str("skipped_no_ssh_key"),
            Self::SkippedOffline => f.write_str("skipped_offline"),
            Self::SkippedSharedHost => f.write_str("skipped_shared_host"),
            Self::Failed(reason) => write!(f, "failed: {reason}"),
        }
    }
}

impl AgentCleanup {
    /// What the user has to be told when the host may still be on the server.
    pub fn warning(&self) -> Option<String> {
        match self {
            Self::Uninstalled | Self::SkippedNoAgent => None,
            Self::SkippedLocal => Some("openoxide-host was kept because this is the panel's own machine.".into()),
            Self::SkippedNoSshKey => Some("openoxide-host was not removed: the server has no SSH key.".into()),
            Self::SkippedOffline => Some("openoxide-host was not removed: the server is offline.".into()),
            Self::SkippedSharedHost => {
                Some("openoxide-host was kept because another server record uses this machine.".into())
            }
            Self::Failed(reason) => Some(format!("openoxide-host could not be removed: {reason}")),
        }
    }
}

pub async fn uninstall(server: &Server, reachable: bool, key: laravel::Result<Option<SshKey>>) -> AgentCleanup {
    attempt(server, reachable, key)
        .await
        .unwrap_or_else(|error| AgentCleanup::Failed(error.to_string()))
}

async fn attempt(
    server: &Server,
    reachable: bool,
    key: laravel::Result<Option<SshKey>>,
) -> laravel::Result<AgentCleanup> {
    // The other records on this machine: the panel's own, and any at the same address.
    let others = Server::query()
        .filter(Server::id.ne(server.id))
        .filter(Server::is_local.eq(Some(true)) | (Server::host.eq(&server.host) & Server::port.eq(server.port)))
        .get()
        .await?;
    let same_machine = |other: &Server| {
        other.host.trim().eq_ignore_ascii_case(server.host.trim())
            || (server.host_fingerprint.is_some() && other.host_fingerprint == server.host_fingerprint)
    };

    if is_panel_machine(server) || others.iter().any(|o| o.is_local == Some(true) && same_machine(o)) {
        return Ok(AgentCleanup::SkippedLocal);
    }
    if server.agent_token.is_none() && server.agent_status == AgentStatus::Disconnected {
        return Ok(AgentCleanup::SkippedNoAgent);
    }
    if !reachable {
        return Ok(AgentCleanup::SkippedOffline);
    }
    let Some(key) = key? else {
        return Ok(AgentCleanup::SkippedNoSshKey);
    };
    if others.iter().any(same_machine) {
        return Ok(AgentCleanup::SkippedSharedHost);
    }

    let removal = async {
        let session = ssh_agent::connect(server, &key).await?;
        ssh_agent::uninstall(&session, server).await
    };
    Ok(match tokio::time::timeout(TIMEOUT, removal).await {
        Ok(Ok(())) => AgentCleanup::Uninstalled,
        Ok(Err(reason)) => AgentCleanup::Failed(reason),
        Err(_) => AgentCleanup::Failed(format!("timed out after {}s", TIMEOUT.as_secs())),
    })
}

/// Deliberately broad: a wrong `true` leaves a service behind, a wrong `false` takes down the panel's host.
fn is_panel_machine(server: &Server) -> bool {
    let config = laravel::config();
    let settings = config.section::<Servers>();
    let host = server.host.trim().trim_start_matches('[').trim_end_matches(']');

    server.is_local == Some(true)
        || host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("host.docker.internal")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
        || settings
            .current_host()
            .is_some_and(|current| host.eq_ignore_ascii_case(current))
        || settings
            .public_ip
            .as_deref()
            .map(str::trim)
            .is_some_and(|ip| !ip.is_empty() && (host == ip || server.public_ip.as_deref() == Some(ip)))
}
