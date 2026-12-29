use laravel::Enum;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{
    MetricRange, Server, ServerMetric, ServerSetup, ServerSetupStatus, Service, ServiceKind, ServiceStatus,
};
use crate::services::agent::history::ContainerSample;
use crate::services::agent::types::Metrics;

fn default_port() -> i32 {
    22
}

/// Options of `DELETE /servers/{server}`, read from the query string or the body.
#[laravel::query]
pub struct DeleteServer {
    #[default]
    pub force: bool,
    /// Whether a forced removal also drops the node from its Swarm.
    #[default = true]
    pub remove_node: bool,
}

/// Which run `GET /servers/{server}/setup/stream` replays.
#[laravel::query]
pub struct SetupRun {
    pub setup: Option<u64>,
}

/// What a server card needs to know about its newest setup run; the log is streamed separately.
#[derive(Serialize)]
pub struct SetupSummary {
    pub id: u64,
    pub status: ServerSetupStatus,
    pub created_at: Timestamp,
    pub finished_at: Option<Timestamp>,
}

impl From<ServerSetup> for SetupSummary {
    fn from(setup: ServerSetup) -> Self {
        Self {
            id: setup.id,
            status: setup.status,
            created_at: setup.created_at,
            finished_at: setup.finished_at,
        }
    }
}

#[derive(Serialize)]
pub struct ServerListing {
    #[serde(flatten)]
    pub server: Server,
    pub cpu_percent: Option<f64>,
    pub memory_percent: Option<f64>,
    pub mem_used: Option<i64>,
    pub mem_total: Option<i64>,
    pub disk_percent: Option<f64>,
    /// Bytes per second.
    pub net_rx_rate: Option<f64>,
    pub net_tx_rate: Option<f64>,
    #[serde(skip)]
    pub sampled_at: Option<Timestamp>,
    /// Filled by the server list only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_setup: Option<SetupSummary>,
    /// Services assigned here, which decide how a delete is confirmed. Server list only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_count: Option<usize>,
}

/// A server's newest usage reading.
#[derive(Clone, Copy)]
pub struct LatestUsage {
    cpu_percent: f64,
    mem_used: i64,
    mem_total: i64,
    disk_used: i64,
    disk_total: i64,
    net_rates: Option<(f64, f64)>,
    sampled_at: Timestamp,
}

impl From<Metrics> for LatestUsage {
    fn from(live: Metrics) -> Self {
        let bytes = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
        Self {
            cpu_percent: live.cpu_percent,
            mem_used: bytes(live.mem_used),
            mem_total: bytes(live.mem_total),
            disk_used: bytes(live.disk_used),
            disk_total: bytes(live.disk_total),
            net_rates: None,
            sampled_at: laravel::now().into(),
        }
    }
}

impl From<ServerMetric> for LatestUsage {
    fn from(row: ServerMetric) -> Self {
        Self {
            cpu_percent: row.cpu_percent,
            mem_used: row.mem_used,
            mem_total: row.mem_total,
            disk_used: row.disk_used,
            disk_total: row.disk_total,
            net_rates: Some((row.net_rx_rate, row.net_tx_rate)),
            sampled_at: row.recorded_at,
        }
    }
}

impl LatestUsage {
    /// A live reading carries only traffic counters, so its rates come from the newest stored sample.
    pub fn with_rates_of(self, stored: Option<Self>) -> Self {
        Self {
            net_rates: self.net_rates.or_else(|| stored.and_then(|usage| usage.net_rates)),
            ..self
        }
    }
}

impl ServerListing {
    pub fn new(server: Server, usage: Option<LatestUsage>) -> Self {
        let memory = usage.filter(|usage| usage.mem_total > 0);
        Self {
            cpu_percent: usage.map(|usage| usage.cpu_percent),
            memory_percent: memory.map(|usage| usage.mem_used as f64 / usage.mem_total as f64 * 100.0),
            mem_used: memory.map(|usage| usage.mem_used),
            mem_total: memory.map(|usage| usage.mem_total),
            disk_percent: usage
                .filter(|usage| usage.disk_total > 0)
                .map(|usage| usage.disk_used as f64 / usage.disk_total as f64 * 100.0),
            net_rx_rate: usage.and_then(|usage| usage.net_rates).map(|(rx, _)| rx),
            net_tx_rate: usage.and_then(|usage| usage.net_rates).map(|(_, tx)| tx),
            sampled_at: usage.map(|usage| usage.sampled_at),
            latest_setup: None,
            service_count: None,
            server,
        }
    }
}

#[laravel::input]
#[validate(authenticated)]
pub struct StoreServer {
    #[validate(required, max_length(120))]
    pub name: String,
    #[validate(required, max_length(255))]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: i32,
    pub username: Option<String>,
    pub ssh_key_id: u64,
    pub bootstrap_password: Option<String>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct TestServerInput {
    #[validate(required, max_length(255))]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: i32,
    pub username: Option<String>,
    pub ssh_key_id: u64,
}

#[laravel::input]
#[validate(authenticated)]
pub struct UpdateServer {
    #[validate(required, max_length(120))]
    pub name: String,
    #[validate(required, max_length(255))]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: i32,
    pub username: Option<String>,
    pub ssh_key_id: Option<u64>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct OpenTerminalInput {
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub shell: Option<String>,
    /// The compose service to open a shell in; only for compose stacks.
    pub service_name: Option<String>,
    /// The Swarm task whose container to open a shell in; the first running one when empty.
    pub task_id: Option<String>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct RunAgentCommand {
    #[validate(required, max_length(32))]
    pub kind: String,
    pub name: Option<String>,
    pub image: Option<String>,
    pub tail: Option<u32>,
    pub url: Option<String>,
    pub dest: Option<String>,
    pub dir: Option<String>,
    pub branch: Option<String>,
}

impl RunAgentCommand {
    /// Only these typed commands can be requested from the browser; there is no raw shell.
    pub fn into_kind(self) -> Result<crate::services::agent::commands::CommandKind, String> {
        use crate::services::agent::commands::CommandKind;

        let name = || {
            self.name
                .clone()
                .filter(|v| !v.is_empty())
                .ok_or("A container name is required.")
        };
        let kind = match self.kind.as_str() {
            "ping" => CommandKind::Ping,
            "docker_ps" => CommandKind::DockerPs,
            "docker_stop" => CommandKind::DockerStop { name: name()? },
            "docker_restart" => CommandKind::DockerRestart { name: name()? },
            "docker_logs" => CommandKind::DockerLogs {
                name: name()?,
                tail: self.tail,
            },
            "docker_run" => CommandKind::DockerRun {
                image: self
                    .image
                    .clone()
                    .filter(|v| !v.is_empty())
                    .ok_or("An image is required.")?,
                name: name()?,
                env: vec![],
                ports: vec![],
                args: vec![],
            },
            "git_pull" => CommandKind::GitPull {
                dir: self
                    .dir
                    .clone()
                    .filter(|v| !v.is_empty())
                    .ok_or("A directory is required.")?,
            },
            "git_clone" => CommandKind::GitClone {
                url: self
                    .url
                    .clone()
                    .filter(|v| !v.is_empty())
                    .ok_or("A repository URL is required.")?,
                dest: self
                    .dest
                    .clone()
                    .filter(|v| !v.is_empty())
                    .ok_or("A destination is required.")?,
                branch: self.branch.clone().filter(|v| !v.is_empty()),
            },
            other => return Err(format!("Unsupported command: {other}")),
        };

        Ok(kind)
    }
}

#[derive(serde::Serialize)]
pub struct LiveContainersResponse {
    pub containers: Vec<crate::services::server::containers::LiveContainer>,
}

/// An application of the panel that is deployed on the server being viewed.
#[derive(Serialize)]
pub struct ServerApplication {
    pub id: u64,
    pub name: String,
    pub kind: ServiceKind,
    pub status: ServiceStatus,
    pub image: Option<String>,
    pub domain: Option<String>,
    pub project_id: u64,
    pub project_name: Option<String>,
}

impl ServerApplication {
    pub fn new(service: Service, project_name: Option<String>) -> Self {
        Self {
            id: service.id,
            name: service.name,
            kind: service.kind,
            status: service.status,
            image: service.image,
            domain: service.domain,
            project_id: service.project_id,
            project_name,
        }
    }
}

#[laravel::query]
pub struct MetricsQuery {
    pub range: Option<MetricRange>,
}

#[derive(Serialize)]
pub struct ContainerHistory {
    pub name: String,
    pub service_id: Option<u64>,
    pub samples: Vec<ContainerSample>,
}

#[derive(Serialize)]
pub struct ContainerHistoryResponse {
    pub range: MetricRange,
    /// `false` while the host that keeps the history cannot be asked.
    pub available: bool,
    pub containers: Vec<ContainerHistory>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum UnitListing {
    Full,
    /// The quick listing shown while the rest is read.
    Brief,
}

impl From<UnitListing> for os::service::UnitDetail {
    fn from(listing: UnitListing) -> Self {
        match listing {
            UnitListing::Full => Self::Full,
            UnitListing::Brief => Self::Brief,
        }
    }
}

#[laravel::query]
pub struct UnitsQuery {
    pub detail: Option<UnitListing>,
}
