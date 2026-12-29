//! Looking after the server itself: pruning its Docker, and one look at it in a single round trip.

use crate::services::server::{disk_usage, prune_target};
use agent_proto_macros::host_service;

use os::DockerDiskUsage;
use os::network::listening::ListeningSocket;

use crate::prelude::*;

#[host_service]
impl Server {
    /// Prunes each target in turn, carrying on past failures.
    #[task(CleanupServer)]
    async fn cleanup(
        /// In the order they are pruned.
        targets: Vec<PruneTarget>,
        /// A container prune is skipped while this one is not running.
        proxy_container: String,
    ) -> Result<CleanupServerReport, String> {
        let targets = &targets;
        let proxy_container = &proxy_container;
        let docker = ctx::docker();
        let total = u32::try_from(targets.len()).unwrap_or(u32::MAX);
        let mut reports = Vec::with_capacity(targets.len());
        for (completed, &target) in (1..).zip(targets) {
            emit::step(format!("Pruning {}", target.label()));
            let report = prune_target(&docker, target, proxy_container).await;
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

    /// Reads only; a command that fails is reported in its own section.
    #[task(CollectDiagnostics)]
    async fn diagnostics() -> Result<HostDiagnostics, String> {
        crate::services::server::diagnostics().await
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PruneTarget {
    Images,
    Containers,
    Volumes,
    BuildCache,
    Networks,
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

/// What one command said, or why it could not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DiagnosticSection {
    Read { output: String },
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostDiagnostics {
    pub os: DiagnosticSection,
    pub disk: DiagnosticSection,
    pub memory: DiagnosticSection,
    pub failed_units: DiagnosticSection,
    pub ports: Vec<ListeningSocket>,
    pub ports_error: Option<String>,
    pub docker_version: DiagnosticSection,
    pub containers: DiagnosticSection,
}
