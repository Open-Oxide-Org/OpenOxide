//! Prunes a server's Docker, then reads what is left on disk.

use os::docker::DockerCli;
use os::exec::ExecError;
use os::{DockerDiskUsage, parse_reclaimed_bytes};
use serde::{Deserialize, Serialize};

use crate::{ctx, emit, host_task};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PruneTarget {
    Images,
    Containers,
    Volumes,
    BuildCache,
    Networks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetStatus {
    Succeeded,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TargetReport {
    pub target: PruneTarget,
    pub status: TargetStatus,
    pub reclaimed_bytes: i64,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CleanupServerReport {
    pub targets: Vec<TargetReport>,
    /// Read after pruning; `None` when Docker could not be asked.
    pub disk_usage: Option<DockerDiskUsage>,
}

/// Prunes each target in turn, carrying on past failures.
#[host_task]
pub async fn cleanup_server(
    /// In the order they are pruned.
    targets: Vec<PruneTarget>,
    /// A container prune is skipped while this one is not running.
    proxy_container: String,
) -> Result<CleanupServerReport, String> {
    let docker = ctx::docker();
    let total = u32::try_from(targets.len()).unwrap_or(u32::MAX);
    let mut reports = Vec::with_capacity(targets.len());
    for (completed, target) in (1..).zip(targets) {
        emit::step(format!("Pruning {}", target.label()));
        let report = prune_target(&docker, target, &proxy_container).await;
        if let Some(detail) = &report.detail {
            emit::log(format!("{}: {detail}", target.label()));
        }
        emit::progress(completed, total);
        reports.push(report);
    }
    emit::step("Reading disk usage");
    Ok(CleanupServerReport {
        targets: reports,
        disk_usage: disk_usage(&docker).await.ok(),
    })
}

pub async fn disk_usage(docker: &DockerCli) -> Result<DockerDiskUsage, String> {
    docker.system().df().run().await.map_err(|error| failure(&error))
}

impl PruneTarget {
    fn label(self) -> &'static str {
        match self {
            Self::Images => "images",
            Self::Containers => "containers",
            Self::Volumes => "volumes",
            Self::BuildCache => "build cache",
            Self::Networks => "networks",
        }
    }
}

async fn prune_target(docker: &DockerCli, target: PruneTarget, proxy: &str) -> TargetReport {
    if target == PruneTarget::Containers
        && let Some(reason) = proxy_at_risk(docker, proxy).await
    {
        return TargetReport {
            target,
            status: TargetStatus::Skipped,
            reclaimed_bytes: 0,
            detail: Some(reason),
        };
    }

    let output = match target {
        PruneTarget::Images => docker.images().prune().all(true).run().await,
        PruneTarget::Containers => docker.containers().prune().run().await,
        PruneTarget::Volumes => docker.volumes().prune().all(false).run().await,
        PruneTarget::BuildCache => docker.system().build_cache_prune().all(true).run().await,
        PruneTarget::Networks => docker.networks().prune().run().await,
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
async fn proxy_at_risk(docker: &DockerCli, proxy: &str) -> Option<String> {
    let state = docker
        .containers()
        .inspect_cmd(proxy)
        .format("{{.State.Status}}")
        .run()
        .await;
    match state {
        Ok(output) if output.stdout.trim() == "running" => None,
        Ok(_) => Some(format!(
            "Skipped because the {proxy} proxy is not running and would be deleted. Start it first."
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
