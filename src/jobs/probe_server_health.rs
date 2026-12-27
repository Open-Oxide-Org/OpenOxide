use std::time::Duration;

use laravel::model::update;
use laravel::queue::{Queueable, job};

use crate::events::{AgentStale, ServerReachable};
use crate::models::{Server, ServerStatus, SshKey};
use crate::services::{agent, ssh};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const FAILURES_BEFORE_OFFLINE: i32 = 3;

/// Checks over SSH that a server without a live agent is still reachable.
#[derive(Queueable)]
pub struct ProbeServerHealth {
    pub server_id: u64,
}

#[job(timeout = 1.minutes(), unique_for = 2.minutes())]
impl ProbeServerHealth {
    fn unique_id(&self) -> u64 {
        self.server_id
    }

    async fn handle(self) -> laravel::Result<()> {
        let Some(server) = self.probeable().await? else {
            return Ok(());
        };
        let Some(key_id) = server.ssh_key_id else {
            return Ok(());
        };
        let Some(key) = SshKey::find(key_id).await? else {
            return Ok(());
        };

        let probe = async {
            let fingerprint = ssh::trusted_host_key(&server).await?;
            ssh::probe_raw_ssh(&server.host, server.port, &server.username, &key, Some(&fingerprint)).await
        };
        let outcome = match tokio::time::timeout(PROBE_TIMEOUT, probe).await {
            Ok(result) => result.map(drop),
            Err(_) => Err("SSH health check timed out.".to_string()),
        };

        // The probe takes seconds; the agent may have connected meanwhile.
        match self.probeable().await? {
            Some(mut server) => record_probe(&mut server, outcome).await,
            None => Ok(()),
        }
    }
}

impl ProbeServerHealth {
    async fn probeable(&self) -> laravel::Result<Option<Server>> {
        Ok(Server::find(self.server_id)
            .await?
            .filter(|server| server.status != ServerStatus::Pending && !agent::is_live(server)))
    }
}

/// Applies one probe result: a success is `Online` at once, `Offline` takes several failures in a row.
pub async fn record_probe(server: &mut Server, outcome: Result<(), String>) -> laravel::Result<()> {
    match outcome {
        Ok(()) => record_success(server).await,
        Err(reason) => record_failure(server, reason).await,
    }
}

async fn record_success(server: &mut Server) -> laravel::Result<()> {
    let recovered = server.status == ServerStatus::Offline;
    update!(server {
        status: ServerStatus::Online,
        check_failures: 0,
        last_checked_at: Some(laravel::now()),
    })
    .await?;

    if recovered {
        update!(server {
            stale_alerted_at: None::<laravel::time::Timestamp>
        })
        .await?;
        let _ = ServerReachable {
            server_id: server.id,
            user_id: server.user_id,
            server_name: server.name.clone(),
        }
        .dispatch()
        .await;
    }

    Ok(())
}

async fn record_failure(server: &mut Server, reason: String) -> laravel::Result<()> {
    let failures = server.check_failures.saturating_add(1);
    update!(server {
        check_failures: failures,
        last_checked_at: Some(laravel::now()),
    })
    .await?;

    if failures < FAILURES_BEFORE_OFFLINE || server.status == ServerStatus::Offline {
        return Ok(());
    }

    update!(server {
        status: ServerStatus::Offline
    })
    .await?;
    // The agent checks may have alerted for this outage already.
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
