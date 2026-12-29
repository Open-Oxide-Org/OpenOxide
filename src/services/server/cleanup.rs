//! Docker disk usage and pruning on one server or across its Swarm, through the agent or over SSH.

use std::fmt;

use futures_util::future::join_all;
use host_tasks::{PruneTarget, TargetStatus, disk_usage};
use laravel::cache;
use laravel::prelude::*;
use os::exec::CommandExecutor;
use os::{DockerDiskUsage, OsCli};
use serde::Serialize;

use crate::events::AuditRecorded;
use crate::models::server_cleanup::{
    CleanupRecord, CleanupStatus, CleanupTarget, CleanupTrigger, create_run, finish_run,
};
use crate::models::{Server, ServerStatus, User};
use crate::services::agent::types::TRAEFIK_CONTAINER;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
use crate::services::server::inspection::Inspected;
use crate::services::server::snapshot;
use crate::services::swarm;

/// Containers go first so the images they held become unused in the same run.
const PRUNE_ORDER: [CleanupTarget; 5] = [
    CleanupTarget::Containers,
    CleanupTarget::Images,
    CleanupTarget::Volumes,
    CleanupTarget::BuildCache,
    CleanupTarget::Networks,
];

#[derive(Debug)]
pub enum CleanupError {
    NoTargets,
    AlreadyRunning,
    Failed(laravel::Error),
}

impl fmt::Display for CleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTargets => f.write_str("Pick at least one thing to clean."),
            Self::AlreadyRunning => f.write_str("A cleanup is already running on this server."),
            Self::Failed(error) => error.fmt(f),
        }
    }
}

impl From<laravel::Error> for CleanupError {
    fn from(error: laravel::Error) -> Self {
        Self::Failed(error)
    }
}

pub struct CleanupOutcome {
    pub run: CleanupRecord,
    /// Read after pruning; `None` when the server could not be asked.
    pub disk_usage: Option<DockerDiskUsage>,
}

/// What a cluster-wide cleanup did on one node.
#[derive(Debug, Serialize)]
pub struct NodeCleanup {
    pub server_id: u64,
    pub name: String,
    /// `None` when nothing was attempted on the node.
    pub run: Option<CleanupRecord>,
    pub warning: Option<String>,
}

impl From<CleanupTarget> for PruneTarget {
    fn from(target: CleanupTarget) -> Self {
        match target {
            CleanupTarget::Images => Self::Images,
            CleanupTarget::Containers => Self::Containers,
            CleanupTarget::Volumes => Self::Volumes,
            CleanupTarget::BuildCache => Self::BuildCache,
            CleanupTarget::Networks => Self::Networks,
        }
    }
}

impl From<PruneTarget> for CleanupTarget {
    fn from(target: PruneTarget) -> Self {
        match target {
            PruneTarget::Images => Self::Images,
            PruneTarget::Containers => Self::Containers,
            PruneTarget::Volumes => Self::Volumes,
            PruneTarget::BuildCache => Self::BuildCache,
            PruneTarget::Networks => Self::Networks,
        }
    }
}

async fn executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)?.script_executor().await
}

pub async fn inspect_disk_usage(server: &Server) -> Inspected<DockerDiskUsage> {
    let read = async {
        let executor = executor(server).await?;
        disk_usage(&OsCli::new(&executor).docker()).await
    };
    match read.await {
        Ok(report) => Inspected::Ready { report },
        Err(reason) => Inspected::Unavailable { reason },
    }
}

/// Prunes each target in turn, carrying on past failures, and records the run.
pub async fn run_cleanup(
    server: &Server,
    targets: &[CleanupTarget],
    trigger: CleanupTrigger,
) -> Result<CleanupOutcome, CleanupError> {
    let targets: Vec<CleanupTarget> = PRUNE_ORDER
        .into_iter()
        .filter(|target| targets.contains(target))
        .collect();
    if targets.is_empty() {
        return Err(CleanupError::NoTargets);
    }

    cache::lock(&format!("servers.{}.cleanup", server.id), 35.minutes())?
        .get(async || {
            let outcome = prune(server, targets, trigger).await;
            snapshot::invalidate(server.id).await?;
            outcome
        })
        .await?
        .ok_or(CleanupError::AlreadyRunning)
}

/// Records who ran a cleanup by hand, whether it ran, failed or could not start.
pub async fn audit_manual_run(user: &User, server: &Server, run: Result<&CleanupRecord, impl fmt::Display>) {
    let detail = match run {
        Ok(CleanupRecord { run, log }) => {
            let targets: Vec<String> = run.targets.iter().map(ToString::to_string).collect();
            let targets = targets.join(", ");
            // Docker's messages stay in the run's log file; the audit row keeps only the outcome.
            match run.status {
                CleanupStatus::Failed => format!("{targets} (failed)"),
                _ if log.error.is_some() => format!("{targets} (succeeded with warnings)"),
                _ => format!("{targets} (succeeded)"),
            }
        }
        Err(error) => format!("failed: {error}"),
    };
    let detail: String = detail.chars().take(500).collect();
    AuditRecorded::on(user, "server.cleanup_run", server)
        .detail(&detail)
        .await;
}

/// The servers of this one's Swarm that share access with it; only itself outside a Swarm.
pub async fn cluster_members(server: &Server) -> laravel::Result<Vec<Server>> {
    let mut peers = server.accessible_peers().await?;
    let Some(cluster) = swarm::clusters(&peers)
        .into_iter()
        .find(|cluster| cluster.server_ids.contains(&server.id))
    else {
        return Ok(vec![server.clone()]);
    };
    peers.retain(|peer| cluster.server_ids.contains(&peer.id));
    peers.sort_by_key(|peer| peer.id);
    Ok(peers)
}

/// Runs [`run_cleanup`] on every online node at once. A node that cannot be cleaned is reported
/// with a warning and never stops the others.
pub async fn run_cluster_cleanup(
    members: &[Server],
    targets: &[CleanupTarget],
    trigger: CleanupTrigger,
) -> Result<Vec<NodeCleanup>, CleanupError> {
    if targets.is_empty() {
        return Err(CleanupError::NoTargets);
    }
    Ok(join_all(members.iter().map(|server| clean_node(server, targets, trigger))).await)
}

async fn clean_node(server: &Server, targets: &[CleanupTarget], trigger: CleanupTrigger) -> NodeCleanup {
    let (run, warning) = if server.status != ServerStatus::Online {
        (None, Some("Skipped because the server is not online.".to_string()))
    } else {
        match run_cleanup(server, targets, trigger).await {
            Ok(outcome) => {
                let warning = outcome.run.log.error.clone();
                (Some(outcome.run), warning)
            }
            Err(error) => (None, Some(error.to_string())),
        }
    };
    NodeCleanup {
        server_id: server.id,
        name: server.name.clone(),
        run,
        warning,
    }
}

async fn prune(
    server: &Server,
    targets: Vec<CleanupTarget>,
    trigger: CleanupTrigger,
) -> laravel::Result<CleanupOutcome> {
    let mut run = create_run(server.id, trigger, targets.clone()).await?;

    let server_id = server.id;
    // Names what to prune and nothing secret, so a worker without the link may queue it.
    let report = Host::on(server)
        .server()
        .cleanup(
            targets.into_iter().map(PruneTarget::from).collect(),
            TRAEFIK_CONTAINER.to_string(),
        )
        .allow_mailbox()
        .on_event(|event| tracing::debug!(server = server_id, ?event, "server cleanup"))
        .await;
    let report = match report {
        Ok(report) => report,
        Err(reason) => {
            finish_run(&mut run, CleanupStatus::Failed, 0, None, Some(reason.to_string())).await?;
            return Ok(CleanupOutcome {
                run: run.into_record().await,
                disk_usage: None,
            });
        }
    };
    let reports = report.targets;

    let status = if reports.iter().any(|report| report.status == TargetStatus::Failed) {
        CleanupStatus::Failed
    } else {
        CleanupStatus::Succeeded
    };
    let reclaimed = reports.iter().map(|report| report.reclaimed_bytes).sum();
    let notes: Vec<String> = reports
        .iter()
        .filter(|report| report.status != TargetStatus::Succeeded)
        .filter_map(|report| {
            let target = CleanupTarget::from(report.target);
            Some(format!("{target}: {}", report.detail.as_deref()?))
        })
        .collect();
    finish_run(
        &mut run,
        status,
        reclaimed,
        Some(serde_json::to_value(&reports)?),
        (!notes.is_empty()).then(|| notes.join("; ")),
    )
    .await?;

    Ok(CleanupOutcome {
        run: run.into_record().await,
        disk_usage: report.disk_usage,
    })
}
