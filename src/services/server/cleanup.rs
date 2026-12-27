//! Docker disk usage and pruning on one server or across its Swarm, through the agent or over SSH.

use std::fmt;

use futures_util::future::join_all;
use laravel::cache;
use laravel::prelude::*;
use os::docker::DockerCli;
use os::exec::{CommandExecutor, ExecError};
use os::{DockerDiskUsage, OsCli, parse_reclaimed_bytes};
use serde::Serialize;

use crate::events::AuditRecorded;
use crate::models::server_cleanup::{
    CleanupStatus, CleanupTarget, CleanupTrigger, ServerCleanupRun, create_run, finish_run,
};
use crate::models::{Server, ServerStatus, User};
use crate::services::agent::types::TRAEFIK_CONTAINER;
use crate::services::server::executor::ServerExecutor;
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
    pub run: ServerCleanupRun,
    /// Read after pruning; `None` when the server could not be asked.
    pub disk_usage: Option<DockerDiskUsage>,
}

/// What a cluster-wide cleanup did on one node.
#[derive(Debug, Serialize)]
pub struct NodeCleanup {
    pub server_id: u64,
    pub name: String,
    /// `None` when nothing was attempted on the node.
    pub run: Option<ServerCleanupRun>,
    pub warning: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum TargetStatus {
    Succeeded,
    Failed,
    Skipped,
}

#[derive(Debug, Serialize)]
struct TargetReport {
    target: CleanupTarget,
    status: TargetStatus,
    reclaimed_bytes: i64,
    detail: Option<String>,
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

async fn disk_usage(docker: &DockerCli) -> Result<DockerDiskUsage, String> {
    docker.system().df().run().await.map_err(|error| failure(&error))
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
pub async fn audit_manual_run(user: &User, server: &Server, run: Result<&ServerCleanupRun, impl fmt::Display>) {
    let detail = match run {
        Ok(run) => {
            let targets: Vec<String> = run.targets.iter().map(ToString::to_string).collect();
            let targets = targets.join(", ");
            match &run.error {
                None => format!("{targets} (succeeded)"),
                Some(error) if run.status == CleanupStatus::Failed => format!("{targets} (failed: {error})"),
                Some(error) => format!("{targets} (succeeded: {error})"),
            }
        }
        Err(error) => format!("failed: {error}"),
    };
    let detail: String = detail.chars().take(500).collect();
    AuditRecorded::emit(
        user,
        "server.cleanup_run",
        "infrastructure",
        "server",
        Some(&server.name),
        Some(&detail),
    )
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
                let warning = outcome.run.error.clone();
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

    let executor = match executor(server).await {
        Ok(executor) => executor,
        Err(reason) => {
            finish_run(&mut run, CleanupStatus::Failed, 0, None, Some(reason)).await?;
            return Ok(CleanupOutcome { run, disk_usage: None });
        }
    };
    let docker = OsCli::new(&executor).docker();

    let mut reports = Vec::with_capacity(targets.len());
    for target in targets {
        reports.push(prune_target(&docker, target).await);
    }

    let status = if reports
        .iter()
        .any(|report| matches!(report.status, TargetStatus::Failed))
    {
        CleanupStatus::Failed
    } else {
        CleanupStatus::Succeeded
    };
    let reclaimed = reports.iter().map(|report| report.reclaimed_bytes).sum();
    let notes: Vec<String> = reports
        .iter()
        .filter(|report| !matches!(report.status, TargetStatus::Succeeded))
        .filter_map(|report| Some(format!("{}: {}", report.target, report.detail.as_deref()?)))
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
        run,
        disk_usage: disk_usage(&docker).await.ok(),
    })
}

async fn prune_target(docker: &DockerCli, target: CleanupTarget) -> TargetReport {
    if target == CleanupTarget::Containers
        && let Some(reason) = proxy_at_risk(docker).await
    {
        return TargetReport {
            target,
            status: TargetStatus::Skipped,
            reclaimed_bytes: 0,
            detail: Some(reason),
        };
    }

    let output = match target {
        CleanupTarget::Images => docker.images().prune().all(true).run().await,
        CleanupTarget::Containers => docker.containers().prune().run().await,
        CleanupTarget::Volumes => docker.volumes().prune().all(false).run().await,
        CleanupTarget::BuildCache => docker.system().build_cache_prune().all(true).run().await,
        CleanupTarget::Networks => docker.networks().prune().run().await,
    };
    match output {
        Ok(output) => TargetReport {
            target,
            status: TargetStatus::Succeeded,
            reclaimed_bytes: i64::try_from(parse_reclaimed_bytes(&output.stdout)).unwrap_or(i64::MAX),
            detail: None,
        },
        Err(error) => TargetReport {
            target,
            status: TargetStatus::Failed,
            reclaimed_bytes: 0,
            detail: Some(failure(&error)),
        },
    }
}

/// A stopped proxy would be deleted by a container prune, taking every route with it.
async fn proxy_at_risk(docker: &DockerCli) -> Option<String> {
    let state = docker
        .containers()
        .inspect_cmd(TRAEFIK_CONTAINER)
        .format("{{.State.Status}}")
        .run()
        .await;
    match state {
        Ok(output) if output.stdout.trim() == "running" => None,
        Ok(_) => Some(format!(
            "Skipped because the {TRAEFIK_CONTAINER} proxy is not running and would be deleted. Start it first."
        )),
        Err(error) if failure(&error).to_ascii_lowercase().contains("no such") => None,
        Err(error) => Some(format!(
            "Skipped because the proxy container could not be checked: {}",
            failure(&error)
        )),
    }
}

fn failure(error: &ExecError) -> String {
    match error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => stderr.trim().to_string(),
        other => other.to_string(),
    }
}
