//! One look at a host, gathered where it is, so a slow link costs one round trip.

use std::time::Duration;

use os::OsCli;
use os::exec::{ExecError, ExecOutput, ExecResult};
use os::network::listening::{ListeningSocket, parse_sockets};
use serde::{Deserialize, Serialize};

use crate::{ctx, host_task};

/// No single command may hold the rest of the report up.
const SECTION_TIMEOUT: Duration = Duration::from_secs(20);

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

/// Reads only; a command that fails is reported in its own section.
#[host_task]
pub async fn collect_diagnostics() -> Result<HostDiagnostics, String> {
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

fn failed(reason: impl ToString) -> DiagnosticSection {
    DiagnosticSection::Failed {
        reason: reason.to_string(),
    }
}

async fn bounded(run: impl Future<Output = ExecResult<ExecOutput>>) -> DiagnosticSection {
    match tokio::time::timeout(SECTION_TIMEOUT, run).await {
        Ok(Ok(output)) => DiagnosticSection::Read { output: output.stdout },
        Ok(Err(ExecError::CommandFailed { stderr, .. })) => failed(stderr.trim()),
        Ok(Err(error)) => failed(error),
        Err(elapsed) => failed(elapsed),
    }
}
