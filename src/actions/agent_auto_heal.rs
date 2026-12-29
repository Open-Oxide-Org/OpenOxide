//! Puts a lost `openoxide-host` back over SSH. It only touches a host that had an agent, has stayed
//! away past a grace window and was not repaired recently. Callers hold the server's lease.

use async_trait::async_trait;
use laravel::model::update;
use os::ssh::RusshSession;
use serde::Serialize;

use crate::config::agent::Agent;
use crate::events::{AgentAutoHealed, AuditRecorded};
use crate::jobs::EnsureHostTools;
use crate::models::{Server, ServerTransport, User};
use crate::services::agent::{self, releases};
use crate::services::ssh_agent;

/// Why a server is left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    NeverEnrolled,
    WithinGrace,
    OptedOut,
    SshTransport,
    NoSshKey,
    CoolingDown,
}

impl Skip {
    /// What to show and alert with, when the server stays down because of this.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Skip::NeverEnrolled | Skip::WithinGrace => None,
            Skip::OptedOut => Some("Automatic agent repair is switched off for this server"),
            Skip::SshTransport => Some("This server is pinned to SSH, so its agent is not repaired"),
            Skip::NoSshKey => Some("No SSH key is attached for recovery"),
            Skip::CoolingDown => {
                Some("The agent went away again soon after a repair; it is retried after the cooldown")
            }
        }
    }
}

pub fn eligibility(server: &Server) -> Result<(), Skip> {
    let settings = laravel::config();
    let config = settings.section::<Agent>();
    if server.agent_version.is_none() && server.agent_connected_at.is_none() {
        return Err(Skip::NeverEnrolled);
    }
    let grace_over = agent::seconds_ago(config.auto_heal_grace.as_secs());
    match server.last_heartbeat_at.or(server.agent_connected_at) {
        Some(seen) if seen <= grace_over => {}
        _ => return Err(Skip::WithinGrace),
    }
    if server.agent_auto_heal_disabled {
        return Err(Skip::OptedOut);
    }
    if server.transport == ServerTransport::Ssh {
        return Err(Skip::SshTransport);
    }
    if server.ssh_key_id.is_none() {
        return Err(Skip::NoSshKey);
    }
    let cooled_down = agent::seconds_ago(config.auto_heal_cooldown.as_secs());
    if server.last_agent_heal_at.is_some_and(|at| at > cooled_down) {
        return Err(Skip::CoolingDown);
    }
    Ok(())
}

/// What repair needs from the host.
#[async_trait]
pub trait AgentHost: Sync {
    /// Read only: the unit's `is-active` state, or `None` when the binary or the unit is missing.
    async fn service_state(&self, server: &Server) -> Result<Option<String>, String>;
    async fn restart(&self, server: &Server) -> Result<(), String>;
    async fn reinstall(&self, server: &Server) -> Result<(), String>;
}

pub struct SshHost<'a>(pub &'a RusshSession);

#[async_trait]
impl AgentHost for SshHost<'_> {
    async fn service_state(&self, server: &Server) -> Result<Option<String>, String> {
        ssh_agent::service_state(self.0, server).await
    }

    async fn restart(&self, server: &Server) -> Result<(), String> {
        ssh_agent::restart(self.0, server, None).await
    }

    async fn reinstall(&self, server: &Server) -> Result<(), String> {
        ssh_agent::install(self.0, server, None).await?;
        EnsureHostTools { server_id: server.id }
            .dispatch()
            .await
            .map_err(|e| e.to_string())
            .map(drop)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Repair {
    Restart,
    Reinstall,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Restarted,
    Reinstalled,
    Failed,
}

#[derive(Serialize)]
struct AuditMetadata {
    outcome: Outcome,
}

/// Restarts or reinstalls the agent and waits for it to dial back. `Err` says why it is still away.
pub async fn heal(server: &mut Server, host: &impl AgentHost) -> Result<(), String> {
    // Restarting an outdated binary (e.g. one built before mTLS) would fail the same way forever.
    let repair = match host.service_state(server).await? {
        Some(_) if !outdated(server).await? => Repair::Restart,
        _ => Repair::Reinstall,
    };

    // Recorded first, so a repair that dies half way still starts the cooldown.
    update!(server {
        last_agent_heal_at: Some(laravel::now())
    })
    .await
    .map_err(|e| e.to_string())?;

    let result = apply(server, host, repair).await;
    let outcome = match (&result, repair) {
        (Err(_), _) => Outcome::Failed,
        (Ok(()), Repair::Restart) => Outcome::Restarted,
        (Ok(()), Repair::Reinstall) => Outcome::Reinstalled,
    };
    audit(server, outcome).await.map_err(|e| e.to_string())?;

    // An outage already alerted for is closed by the reconnect itself.
    if result.is_ok() && server.stale_alerted_at.is_none() {
        let _ = AgentAutoHealed {
            server_id: server.id,
            user_id: server.user_id,
            server_name: server.name.clone(),
        }
        .dispatch()
        .await;
    }
    result
}

async fn apply(server: &Server, host: &impl AgentHost, repair: Repair) -> Result<(), String> {
    match repair {
        Repair::Restart => host.restart(server).await?,
        Repair::Reinstall => host.reinstall(server).await?,
    }
    let wait = *laravel::config().section::<Agent>().recovery_wait;
    if agent::wait_until_connected(server.id, wait).await {
        return Ok(());
    }
    Err("The host service restarted but did not reconnect to the panel (check `journalctl -u openoxide-host` on the host: TLS/certificate errors are logged there)".to_string())
}

async fn outdated(server: &Server) -> Result<bool, String> {
    if agent::speaks_retired_protocol(server) {
        return Ok(true);
    }
    let Some(arch) = server.agent_arch.as_deref() else {
        return Ok(false);
    };
    let latest = releases::latest_for(arch).await.map_err(|e| e.to_string())?;
    Ok(latest.is_some_and(|release| releases::needs_update(server, &release)))
}

/// Nobody asked for this, so the entry is filed under the server's owner and carries no address.
async fn audit(server: &Server, outcome: Outcome) -> laravel::Result<()> {
    let Some(owner) = User::find(server.user_id).await? else {
        return Ok(());
    };
    let _ = AuditRecorded {
        user_id: owner.id,
        workspace_id: server.workspace_id,
        user_email: owner.email,
        action: "server.agent_auto_healed".into(),
        category: "infrastructure".into(),
        resource_type: "server".into(),
        resource_name: Some(server.name.clone()),
        ip_address: None,
        metadata: Some(serde_json::to_string(&AuditMetadata { outcome })?),
        changes: None,
    }
    .dispatch()
    .await;
    Ok(())
}
