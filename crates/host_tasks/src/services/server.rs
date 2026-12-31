use crate::prelude::*;
use crate::runtime::error::host_failure;
use crate::tasks::server::{DiagnosticSection, HostDiagnostics, PruneTarget, TargetReport, TargetStatus};
use os::docker::DockerCli;
use os::exec::{ExecOutput, ExecResult};
use os::network::listening::parse_sockets;
use os::{DockerDiskUsage, parse_reclaimed_bytes};
use std::time::Duration;

/// Reads only; a command that fails is reported in its own section.
pub(crate) async fn diagnostics() -> Result<HostDiagnostics, String> {
    let executor = ctx::executor();
    let os = OsCli::new(&executor);
    let docker = os.docker();
    let (system_info, service, network) = (os.system(), os.service_api(), os.network());
    let (disks, resource, listing) = (os.disk(), os.resource(), docker.system());
    let inventory = docker.containers();
    let (system, disk, memory, failed_units, ports, version, containers) = tokio::join!(
        bounded(system_info.info().run()),
        bounded(disks.list_mounts().run()),
        bounded(resource.memory_usage().run()),
        bounded(service.list_failed().run()),
        bounded(network.listen_ports().run()),
        tokio::time::timeout(SECTION_TIMEOUT, listing.version()),
        tokio::time::timeout(SECTION_TIMEOUT, inventory.ps().all().list()),
    );
    let (ports, ports_error) = match ports {
        DiagnosticSection::Read { output } => (parse_sockets(&output), None),
        DiagnosticSection::Failed { reason } => (Vec::new(), Some(reason)),
    };
    let docker_version = match version {
        Ok(Ok(version)) => DiagnosticSection::Read {
            output: version.server.version,
        },
        Ok(Err(error)) => failed(error),
        Err(elapsed) => failed(elapsed),
    };
    let containers = match containers {
        Ok(Ok(containers)) => DiagnosticSection::Read {
            output: containers
                .iter()
                .map(|container| format!("{}\t{}\t{}", container.names, container.image, container.status))
                .collect::<Vec<_>>()
                .join("\n"),
        },
        Ok(Err(error)) => failed(error),
        Err(elapsed) => failed(elapsed),
    };
    Ok(HostDiagnostics {
        os: system,
        disk,
        memory,
        failed_units,
        ports,
        ports_error,
        docker_version,
        containers,
    })
}

pub async fn disk_usage(docker: &DockerCli) -> Result<DockerDiskUsage, String> {
    docker.system().df().run().await.map_err(|error| host_failure(&error))
}

pub(crate) async fn prune_target(docker: &DockerCli, target: PruneTarget, proxy: &str) -> TargetReport {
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
            detail: Some(host_failure(&error)),
        },
    }
}

/// A stopped proxy would be deleted by a container prune, taking every route with it.
pub(crate) async fn proxy_at_risk(docker: &DockerCli, proxy: &str) -> Option<String> {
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
        Err(error) if host_failure(&error).to_ascii_lowercase().contains("no such") => None,
        Err(error) => Some(format!(
            "Skipped because the proxy container could not be checked: {}",
            host_failure(&error)
        )),
    }
}

/// No single command may hold the rest of the report up.
pub(crate) const SECTION_TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) fn failed(reason: impl ToString) -> DiagnosticSection {
    DiagnosticSection::Failed {
        reason: reason.to_string(),
    }
}

pub(crate) async fn bounded(run: impl Future<Output = ExecResult<ExecOutput>>) -> DiagnosticSection {
    match tokio::time::timeout(SECTION_TIMEOUT, run).await {
        Ok(Ok(output)) => DiagnosticSection::Read { output: output.stdout },
        Ok(Err(ExecError::CommandFailed { stderr, .. })) => failed(stderr.trim()),
        Ok(Err(error)) => failed(error),
        Err(elapsed) => failed(elapsed),
    }
}
