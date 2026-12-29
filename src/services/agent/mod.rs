pub mod commands;
pub mod database_metrics;
pub mod enrollment;
pub mod history;
pub mod identity;
pub mod link;
pub mod registry;
pub mod releases;
pub mod session;
pub mod types;
pub mod update;

use std::time::Duration;

use laravel::model::update;
use laravel::time::{Dates, Timestamp, ToSpan};
use subtle::ConstantTimeEq;

use crate::config::agent::Agent;
use crate::models::{AgentRelease, AgentStatus, Server};

pub use registry::AgentRegistry;

pub fn new_secret() -> String {
    laravel::str::random(48)
}

/// The token a host downloads its binary with: `{server_id}.{secret}`.
pub fn bearer_token(server: &Server) -> Option<String> {
    let secret = server.agent_token.as_ref()?;
    Some(format!("{}.{}", server.id, secret.as_str()))
}

/// Gives a server its agent secret the first time it needs one.
pub async fn ensure_token(server: &mut Server) -> laravel::Result<()> {
    if server.agent_token.is_none() {
        let secret = new_secret();
        update!(server {
            agent_token: Some(secret.as_str())
        })
        .await?;
    }
    Ok(())
}

/// What a link stands on; a change to either part ends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credential {
    endpoint_id: Option<String>,
    token: Option<String>,
}

pub fn credential(server: &Server) -> Credential {
    Credential {
        endpoint_id: server.agent_endpoint_id.clone(),
        token: bearer_token(server),
    }
}

/// Pairs `server` with the host's key. A key belongs to one server, so any other loses it.
pub async fn pair(server: &mut Server, endpoint_id: &str) -> laravel::Result<()> {
    update!(Server::query().filter(Server::agent_endpoint_id.eq(endpoint_id) & Server::id.ne(server.id)) {
        agent_endpoint_id: None::<String>,
        updated_at: laravel::now(),
    })
    .await?;
    update!(server {
        agent_endpoint_id: Some(endpoint_id)
    })
    .await?;
    Ok(())
}

/// `servers.agent_protocol` of a host last linked over gRPC, which this panel no longer speaks.
const GRPC_PROTOCOL: &str = "grpc";

/// Whether the host still runs a build that cannot dial this panel, so only SSH can upgrade it.
pub fn speaks_retired_protocol(server: &Server) -> bool {
    server.agent_protocol == GRPC_PROTOCOL
}

/// Reads the database only, so jobs and web processes agree on whether an agent is alive.
pub fn is_live(server: &Server) -> bool {
    let cutoff = stale_cutoff();

    !speaks_retired_protocol(server)
        && server.agent_status == AgentStatus::Connected
        && server.last_heartbeat_at.is_some_and(|at| at > cutoff)
}

/// Heartbeats older than this are considered missed.
pub fn stale_cutoff() -> Timestamp {
    let stale_after = laravel::config().section::<Agent>().stale_after.as_secs();
    seconds_ago(stale_after)
}

pub fn seconds_ago(seconds: u64) -> Timestamp {
    laravel::now()
        .minus(i64::try_from(seconds).unwrap_or(i64::MAX).seconds())
        .into()
}

const PANEL_STARTED_KEY: &str = "agent:panel_started_at";

/// Server-process tick: remembers when this panel process started so stale checks stay quiet while hosts redial.
pub async fn record_panel_start() -> laravel::Result<()> {
    static RECORDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    if !RECORDED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let now = laravel::now().timestamp().as_second();
        laravel::cache::put(PANEL_STARTED_KEY, now, 1.day()).await?;
    }
    Ok(())
}

pub async fn panel_is_booting() -> bool {
    panel_started_within(laravel::config().section::<Agent>().boot_grace.as_secs()).await
}

pub async fn panel_started_within(seconds: u64) -> bool {
    let started: Option<i64> = laravel::cache::get(PANEL_STARTED_KEY).await.ok().flatten();

    started.is_some_and(|at| laravel::now().timestamp().as_second() < at + i64::try_from(seconds).unwrap_or(i64::MAX))
}

pub async fn wait_until_connected(server_id: u64, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Ok(Some(server)) = Server::find(server_id).await
            && server.agent_status == AgentStatus::Connected
        {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Waits for a connection newer than `previous` from a host running `release`.
pub async fn wait_for_release(
    server_id: u64,
    previous: Option<Timestamp>,
    release: &AgentRelease,
    timeout: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Ok(Some(server)) = Server::find(server_id).await
            && server.agent_status == AgentStatus::Connected
            && server.agent_connected_at != previous
            && releases::runs_release(server.agent_version.as_deref(), release)
        {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Checks a `{server_id}.{secret}` token.
pub async fn authenticate_token(presented: &str) -> Option<Server> {
    let (id, secret) = presented.split_once('.')?;
    let id: u64 = id.parse().ok()?;
    let server = Server::find(id).await.ok().flatten()?;
    let expected = server.agent_token.as_ref()?;

    constant_time_eq(expected.as_str().as_bytes(), secret.as_bytes()).then_some(server)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}

/// The latest published version, spelled as the host reports it when that is the build it runs.
pub async fn releases_summary(arch: &str, reported: Option<&str>) -> laravel::Result<Option<String>> {
    Ok(releases::latest_for(arch).await?.map(|release| {
        match reported.filter(|r| releases::runs_release(Some(r), &release)) {
            Some(reported) => reported.to_string(),
            None => release.version,
        }
    }))
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod tests;
