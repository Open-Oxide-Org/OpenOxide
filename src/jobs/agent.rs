use laravel::model::update;
use laravel::queue::{Attempt, Queueable, job};
use laravel::time::{Dates, Timestamp, ToSpan};
use os::ssh::RusshSession;

use crate::actions::agent_auto_heal::{self, Skip, SshHost};
use crate::actions::server_leases;
use crate::config::agent::Agent;
use crate::events::{AgentStale, AgentStatusChanged};
use crate::jobs::ProbeServerHealth;
use crate::jobs::run_package_operation::resume_package_runs;
use crate::jobs::setup_server::expire_stale_setups;
use crate::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerStatus, SshKey};
use crate::services::agent::{history, releases};
use crate::services::server::host_tools;
use crate::services::{agent, log_files, ssh_agent};

const PENDING_COMMAND_TTL: u64 = 120;
/// For in-flight rows written before commands carried a lease.
const UNLEASED_COMMAND_TTL: u64 = 600;
const UPDATING_GRACE: u64 = 180;
const PRUNE_CHUNK: u64 = 1000;

/// Upgrades `openoxide-host` through its link when the host can replace itself, else reinstalls it
/// over SSH. Either way a build that does not dial back is rolled back.
#[derive(Queueable)]
pub struct UpdateAgent {
    pub server_id: u64,
}

// Outlasts a link upload that times out and is sent again over SSH.
#[job(retry_for = 30.minutes(), max_errors = 2, backoff = 30.seconds(), timeout = 10.minutes())]
impl UpdateAgent {
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        match server_leases::holding(self.server_id, 630, self.update()).await? {
            Some(result) => result,
            None => {
                attempt.release(1.minutes());
                Ok(())
            }
        }
    }
}

impl UpdateAgent {
    async fn update(&self) -> laravel::Result<()> {
        let mut server = Server::query().find_or_fail(self.server_id).await?;
        let Some(arch) = server.agent_arch.clone() else {
            return Ok(());
        };
        let Some(release) = releases::latest_for(&arch).await? else {
            return Ok(());
        };
        if !releases::needs_update(&server, &release) {
            return Ok(());
        }

        update!(server {
            agent_desired_version: Some(release.version.clone())
        })
        .await?;

        if agent::update::available(server.id).await? {
            agent::update::apply(&server, &release)
                .await
                .map_err(laravel::Error::msg)?;
        } else if !self.update_over_ssh(&mut server).await? {
            return Ok(());
        }
        EnsureHostTools { server_id: server.id }.dispatch().await?;
        Ok(())
    }

    /// Whether the host was reached and now has the new build.
    async fn update_over_ssh(&self, server: &mut Server) -> laravel::Result<bool> {
        let key_id = server
            .ssh_key_id
            .ok_or_else(|| laravel::abort_with(422, "Server has no SSH key"))?;
        let key = SshKey::query().find_or_fail(key_id).await?;

        // An unreachable host is left alone rather than retried: the hourly reconcile asks again.
        let session = match ssh_agent::connect(server, &key).await {
            Ok(session) => session,
            Err(error) => {
                update!(server {
                    agent_error: Some(format!("Agent update skipped: {error}"))
                })
                .await?;
                return Ok(false);
            }
        };
        ssh_agent::install(&session, server, None)
            .await
            .map_err(laravel::Error::msg)?;
        Ok(true)
    }
}

/// Installs the host tools an upgraded server lacks. Whatever cannot be installed is reported on
/// the server, and nothing already running there is touched.
#[derive(Queueable)]
pub struct EnsureHostTools {
    pub server_id: u64,
}

#[job(retry_for = 1.hours(), max_errors = 2, backoff = 1.minutes(), timeout = 25.minutes())]
impl EnsureHostTools {
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        let ensure = host_tools::ensure(self.server_id);
        match server_leases::holding(self.server_id, 1530, ensure).await? {
            Some(warning) => {
                let Some(warning) = warning? else {
                    return Ok(());
                };
                update!(Server::query().filter(Server::id.eq(self.server_id)) {
                    agent_error: Some(warning),
                    updated_at: laravel::now(),
                })
                .await?;
                Ok(())
            }
            None => {
                attempt.release(2.minutes());
                Ok(())
            }
        }
    }
}

/// Queues `UpdateAgent` for every connected or recently seen agent that runs an outdated version.
#[derive(Queueable)]
pub struct ReconcileAgentVersions;

#[job]
impl ReconcileAgentVersions {
    async fn handle(self) -> laravel::Result<()> {
        let servers = Server::query()
            .filter(Server::agent_arch.is_not_null())
            .filter(Server::agent_status.eq(AgentStatus::Connected) | Server::agent_status.eq(AgentStatus::Unreachable))
            .get()
            .await?;

        for server in servers {
            let Some(arch) = server.agent_arch.as_deref() else {
                continue;
            };
            let Some(release) = releases::latest_for(arch).await? else {
                continue;
            };

            if releases::needs_update(&server, &release) {
                UpdateAgent { server_id: server.id }.dispatch().await?;
            }
        }

        Ok(())
    }
}

/// Marks agents that stopped sending heartbeats and, once one has been away past the auto-heal grace
/// window, queues SSH recovery for it, again with backoff for as long as it stays down.
#[derive(Queueable)]
pub struct CheckAgentHeartbeat;

#[job(timeout = 1.minutes())]
impl CheckAgentHeartbeat {
    async fn handle(self) -> laravel::Result<()> {
        expire_commands().await?;
        expire_stale_setups().await?;
        resume_package_runs().await?;

        if agent::panel_is_booting().await {
            return Ok(());
        }

        let due = Server::next_recovery_at.is_null() | Server::next_recovery_at.le(laravel::now());
        let stale = Server::query()
            .filter(Server::agent_connected_at.is_not_null())
            .filter(Server::last_heartbeat_at.lt(agent::stale_cutoff()))
            .filter(due)
            .get()
            .await?;

        for mut server in stale {
            let still_updating = server.agent_status == AgentStatus::Updating
                && server
                    .last_heartbeat_at
                    .is_some_and(|at| at > agent::seconds_ago(UPDATING_GRACE));
            if still_updating {
                continue;
            }

            if server.agent_status != AgentStatus::Unreachable {
                update!(server {
                    agent_status: AgentStatus::Unreachable,
                    agent_error: Some("No heartbeat from the host."),
                })
                .await?;
                let _ = AgentStatusChanged {
                    server_id: server.id,
                    user_id: server.user_id,
                    status: "unreachable".into(),
                    version: server.agent_version.clone(),
                }
                .dispatch()
                .await;
                // Recovery can take minutes or be skipped; reachability is answered now.
                ProbeServerHealth { server_id: server.id }.dispatch().await?;
            }

            // A panel that was itself down has not given hosts the grace window to redial.
            let grace = laravel::config().section::<Agent>().auto_heal_grace.as_secs();
            if agent_auto_heal::eligibility(&server) == Err(Skip::WithinGrace)
                || agent::panel_started_within(grace).await
            {
                continue;
            }

            let attempts = server.recovery_attempts.saturating_add(1);
            let retry_at: Timestamp = laravel::now().plus(recovery_backoff(attempts).seconds()).into();
            update!(server {
                recovery_attempts: attempts,
                next_recovery_at: Some(retry_at),
            })
            .await?;
            RecoverAgent { server_id: server.id }.dispatch().await?;
        }

        Ok(())
    }
}

/// Seconds until the next attempt: 5 minutes doubling to an hour. The first step outlasts
/// `RecoverAgent`'s timeout.
fn recovery_backoff(attempts: i32) -> i64 {
    let doublings = attempts.saturating_sub(1).clamp(0, 4);
    (300_i64 << doublings).min(3600)
}

async fn expire_commands() -> laravel::Result<()> {
    update!(AgentCommand::query().filter(
        AgentCommand::status.eq(AgentCommandStatus::Pending)
            & AgentCommand::created_at.lt(agent::seconds_ago(PENDING_COMMAND_TTL))
    ) {
        status: AgentCommandStatus::Timeout,
        finished_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;

    let abandoned = AgentCommand::lease_until.lt(laravel::now())
        | (AgentCommand::lease_until.is_null() & AgentCommand::updated_at.lt(agent::seconds_ago(UNLEASED_COMMAND_TTL)));
    update!(
        AgentCommand::query()
            .filter(AgentCommand::status.is_in(AgentCommandStatus::IN_FLIGHT))
            .filter(abandoned)
    {
        status: AgentCommandStatus::Timeout,
        finished_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;

    Ok(())
}

/// Restarts or reinstalls the host service over SSH and alerts once if the server stays down.
#[derive(Queueable)]
pub struct RecoverAgent {
    pub server_id: u64,
}

#[job(timeout = 4.minutes())]
impl RecoverAgent {
    async fn handle(self) -> laravel::Result<()> {
        // A busy server is skipped; the heartbeat check queues recovery again after its backoff.
        server_leases::holding(self.server_id, 270, self.recover())
            .await?
            .unwrap_or(Ok(()))
    }
}

impl RecoverAgent {
    async fn recover(&self) -> laravel::Result<()> {
        let mut server = Server::query().find_or_fail(self.server_id).await?;
        if agent::is_live(&server) {
            return Ok(());
        }

        if let Err(skip) = agent_auto_heal::eligibility(&server) {
            // The host was not looked at, so its SSH status is left to the health probe.
            return match skip.reason() {
                Some(reason) if server.stale_alerted_at.is_none() => {
                    mark_down(&mut server, reason, skip != Skip::NoSshKey).await
                }
                _ => Ok(()),
            };
        }

        let (reason, ssh_reachable) = match self.connect_over_ssh(&server).await {
            Err(error) => (error, false),
            Ok(session) => match agent_auto_heal::heal(&mut server, &SshHost(&session)).await {
                Ok(()) => return Ok(()),
                Err(error) => (error, true),
            },
        };

        // The repair waited on the host, which may have written to the row meanwhile.
        let mut server = Server::query().find_or_fail(self.server_id).await?;
        mark_down(&mut server, &reason, ssh_reachable).await
    }

    async fn connect_over_ssh(&self, server: &Server) -> Result<RusshSession, String> {
        let key_id = server.ssh_key_id.ok_or("No SSH key is attached for recovery")?;
        let key = SshKey::find(key_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("The SSH key no longer exists")?;
        ssh_agent::connect(server, &key).await
    }
}

/// A server SSH still reaches stays `Online`; only its agent is down.
async fn mark_down(server: &mut Server, reason: &str, ssh_reachable: bool) -> laravel::Result<()> {
    let status = if ssh_reachable {
        server.status
    } else {
        ServerStatus::Offline
    };
    update!(server {
        status: status,
        agent_status: AgentStatus::Unreachable,
        agent_error: Some(reason),
    })
    .await?;

    alert_stale(server, reason.to_string()).await
}

/// Alerts once per outage, whichever check noticed it first.
pub(super) async fn alert_stale(server: &mut Server, reason: String) -> laravel::Result<()> {
    if server.stale_alerted_at.is_some() {
        return Ok(());
    }
    update!(server {
        stale_alerted_at: Some(laravel::now())
    })
    .await?;
    let _ = AgentStale {
        server_id: server.id,
        user_id: server.user_id,
        server_name: server.name.clone(),
        reason,
    }
    .dispatch()
    .await;

    Ok(())
}

/// Averages finished intervals of the metric history into its coarser tiers.
#[derive(Queueable)]
pub struct RollUpMetrics;

#[job(timeout = 5.minutes())]
impl RollUpMetrics {
    async fn handle(self) -> laravel::Result<()> {
        history::roll_up().await?;
        Ok(())
    }
}

/// Deletes metric rows past their tier's retention, after rolling up what they still hold.
#[derive(Queueable)]
pub struct PruneServerMetrics;

#[job(timeout = 5.minutes())]
impl PruneServerMetrics {
    async fn handle(self) -> laravel::Result<()> {
        if history::roll_up().await? {
            let days = u64::from(laravel::config().section::<Agent>().metrics_retention_days);
            history::prune(days * 86_400).await?;
        }
        Ok(())
    }
}

const EXEC_ROW_TTL_SECONDS: u64 = 2 * 3600;

/// Deletes finished mailbox rows. `exec` rows are the panel's own plumbing, read once by the
/// process that queued them, so they are kept for two hours; requested commands are history.
#[derive(Queueable)]
pub struct PruneAgentCommands;

#[job(timeout = 5.minutes())]
impl PruneAgentCommands {
    async fn handle(self) -> laravel::Result<()> {
        let days = u64::from(laravel::config().section::<Agent>().command_retention_days);
        let history = agent::seconds_ago(days * 86_400);
        let plumbing = agent::seconds_ago((days * 86_400).min(EXEC_ROW_TTL_SECONDS));

        for expired in [
            AgentCommand::kind.eq("exec") & AgentCommand::created_at.lt(plumbing),
            AgentCommand::created_at.lt(history),
        ] {
            loop {
                let chunk = AgentCommand::query()
                    .filter(AgentCommand::status.is_in(AgentCommandStatus::FINISHED))
                    .filter(expired.clone())
                    .order_by(AgentCommand::created_at.asc())
                    .limit(PRUNE_CHUNK)
                    .get()
                    .await?;
                if chunk.is_empty() {
                    break;
                }
                log_files::delete_all(chunk.iter().filter_map(|command| command.log_path.clone()).collect()).await;
                AgentCommand::query()
                    .filter(AgentCommand::id.is_in(chunk.iter().map(|command| command.id).collect::<Vec<_>>()))
                    .delete()
                    .await?;
            }
        }
        Ok(())
    }
}
