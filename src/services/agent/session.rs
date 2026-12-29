use std::collections::HashMap;
use std::time::{Duration, Instant};

use agent_proto::AgentClient;
use agent_proto::rpc::CancelExecRequest;
use laravel::cache;
use laravel::container::Inject;
use laravel::model::{create, update};
use laravel::time::{Dates, Timestamp, ToSpan};
use tokio::task::AbortHandle;

use super::history::{self, ContainerRecorder};
use super::registry::AgentRegistry;
use super::types::{ContainerStat, Metrics, ServiceStat};
use crate::config::agent::Agent;
use crate::events::{AgentRecovered, AgentStatusChanged, ServerMetricsUpdated};
use crate::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Resolution, Server, ServerMetric, ServerStatus, Service,
};
use crate::services::deploy::swarm::task_location::runs_tasks;
use crate::services::log_files::{self, LogKind};
use crate::services::log_watch;
use crate::services::server::executor::REATTACH_GRACE;

/// Renewed on every heartbeat, so only a dead owner lets it lapse.
const COMMAND_LEASE_SECONDS: i64 = 90;
pub(crate) const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const METRIC_ROW_EVERY: Duration = Duration::from_secs(60);
const SERVICE_STATS_EVERY: Duration = Duration::from_secs(15);

pub struct Connection {
    pub version: String,
    pub arch: String,
    pub instance_id: String,
    /// Id `AgentRegistry::register` gave this link.
    pub link: u64,
    /// The host records its own metrics history, so the panel's database gets no rows for it.
    pub keeps_history: bool,
    /// The host keeps commands running while the link is down.
    pub detaches: bool,
}

/// A command this link is following.
struct Running {
    task: AbortHandle,
    /// Its id on the host when the command survives the link, so another link can rejoin it.
    host_id: Option<String>,
}

pub(super) struct Session {
    registry: Inject<AgentRegistry>,
    server: Server,
    connection: Connection,
    pub(super) output: HashMap<u64, String>,
    /// Identifies this link as the owner of the commands it claims.
    owner: String,
    running: HashMap<u64, Running>,
    heartbeat_written: Instant,
    metric_row_written: Option<Instant>,
    service_stats_written: Option<Instant>,
    containers: ContainerRecorder,
}

impl Session {
    pub(super) fn new(server: Server, connection: Connection, registry: Inject<AgentRegistry>) -> Self {
        Self {
            registry,
            server,
            connection,
            output: HashMap::new(),
            owner: laravel::str::random(32),
            running: HashMap::new(),
            heartbeat_written: Instant::now(),
            metric_row_written: None,
            service_stats_written: None,
            containers: ContainerRecorder::default(),
        }
    }

    pub(super) fn server_id(&self) -> u64 {
        self.server.id
    }

    pub(super) fn server(&self) -> &Server {
        &self.server
    }

    /// Whether the server is gone or its credential changed. A failed read is not a revocation.
    pub(super) async fn is_revoked(&self, credential: &super::Credential) -> bool {
        match Server::find(self.server.id).await {
            Ok(Some(server)) => super::credential(&server) != *credential,
            Ok(None) => true,
            Err(_) => false,
        }
    }

    /// `update!` writes only what differs from the model in hand, and other processes change the row.
    async fn refresh(&mut self) -> laravel::Result<()> {
        if let Some(server) = Server::find(self.server.id).await? {
            self.server = server;
        }
        Ok(())
    }

    pub(super) async fn mark_connected(&mut self) -> laravel::Result<()> {
        self.refresh().await?;
        let was_alerted = self.server.stale_alerted_at.is_some();
        let server = &mut self.server;

        update!(server {
            agent_status: AgentStatus::Connected,
            agent_connected_at: Some(laravel::now()),
            last_heartbeat_at: Some(laravel::now()),
            agent_version: Some(self.connection.version.clone()),
            agent_arch: Some(self.connection.arch.clone()),
            agent_instance_id: Some(self.connection.instance_id.clone()),
            agent_protocol: super::link::AGENT_PROTOCOL.to_string(),
            stale_alerted_at: None::<laravel::time::Timestamp>,
            agent_error: None::<String>,
            recovery_attempts: 0,
            check_failures: 0,
            next_recovery_at: None::<laravel::time::Timestamp>,
            status: ServerStatus::Online,
        })
        .await?;

        self.announce("connected").await;

        if was_alerted {
            let _ = AgentRecovered {
                server_id: self.server.id,
                user_id: self.server.user_id,
                server_name: self.server.name.clone(),
            }
            .dispatch()
            .await;
        }

        Ok(())
    }

    pub(super) async fn heartbeat(&mut self, metrics: Metrics) {
        self.registry.record_metrics(self.server.id, metrics.clone());
        self.touch_heartbeat().await;
        self.record_metric_row(&metrics).await;
    }

    /// Liveness only: keeps `last_heartbeat_at` fresh (written at most every `heartbeat_write_every`).
    pub(super) async fn touch_heartbeat(&mut self) {
        let write_every = *laravel::config().section::<Agent>().heartbeat_write_every;

        if self.heartbeat_written.elapsed() >= write_every {
            self.heartbeat_written = Instant::now();
            if let Err(error) = self.record_heartbeat().await {
                tracing::warn!(%error, "Could not record agent heartbeat");
            }
        }
    }

    async fn record_heartbeat(&mut self) -> laravel::Result<()> {
        self.refresh().await?;
        let was = self.server.agent_status;
        let server = &mut self.server;
        update!(server {
            last_heartbeat_at: Some(laravel::now()),
            agent_status: if was == AgentStatus::Updating {
                AgentStatus::Updating
            } else {
                AgentStatus::Connected
            },
            status: ServerStatus::Online,
        })
        .await?;

        // The heartbeat check gave up on a link that turned out to be alive.
        if was == AgentStatus::Unreachable {
            self.announce("connected").await;
        }
        Ok(())
    }

    async fn announce(&self, status: &str) {
        let _ = AgentStatusChanged {
            server_id: self.server.id,
            user_id: self.server.user_id,
            status: status.into(),
            version: self.server.agent_version.clone(),
        }
        .dispatch()
        .await;
    }

    async fn record_metric_row(&mut self, metrics: &Metrics) {
        let due = self
            .metric_row_written
            .is_none_or(|at| at.elapsed() >= METRIC_ROW_EVERY);
        if due && !self.connection.keeps_history {
            match store_metrics(self.server.id, metrics).await {
                Ok(_) => self.metric_row_written = Some(Instant::now()),
                Err(error) => tracing::warn!(server_id = self.server.id, %error, "Could not store server metrics"),
            }
        }
        broadcast_metrics(self.server.id, metrics).await;
    }

    pub(super) async fn record_container_history(&mut self, containers: &[ContainerStat]) {
        if self.connection.keeps_history {
            return;
        }
        let at = laravel::now().timestamp();
        if let Err(error) = self.containers.record(self.server.id, containers, at).await {
            tracing::warn!(server_id = self.server.id, %error, "Could not store container metrics");
        }
    }

    /// Caches the latest per-service usage on `services`, for the first paint of a page.
    pub(super) async fn record_service_stats(&mut self, containers: &[ContainerStat]) {
        if self
            .service_stats_written
            .is_some_and(|at| at.elapsed() < SERVICE_STATS_EVERY)
        {
            return;
        }
        self.service_stats_written = Some(Instant::now());
        if let Err(error) = store_service_stats(self.server.id, containers).await {
            tracing::warn!(server_id = self.server.id, %error, "Could not record service stats");
        }
    }

    /// Moves a pending command to this link; `false` when someone else got there first.
    pub(super) async fn claim(&self, id: u64) -> bool {
        let claimed = update!(
            AgentCommand::query()
                .filter(AgentCommand::id.eq(id) & AgentCommand::status.eq(AgentCommandStatus::Pending))
        {
            status: AgentCommandStatus::Sent,
            owner: Some(self.owner.as_str()),
            lease_until: Some(lease_deadline()),
            sent_at: Some(laravel::now()),
            updated_at: laravel::now(),
        })
        .await;
        matches!(claimed, Ok(1))
    }

    pub(super) fn track(&mut self, id: u64, task: AbortHandle, host_id: String) {
        let host_id = self.connection.detaches.then_some(host_id);
        self.running.insert(id, Running { task, host_id });
    }

    pub(super) fn detaches(&self) -> bool {
        self.connection.detaches
    }

    /// Commands a lost link left running on this host.
    pub(super) async fn detached_commands(&self) -> laravel::Result<Vec<AgentCommand>> {
        AgentCommand::query()
            .filter(AgentCommand::server_id.eq(self.server.id))
            .filter(AgentCommand::owner.is_null())
            .filter(AgentCommand::status.is_in(AgentCommandStatus::IN_FLIGHT))
            .get()
            .await
    }

    /// Takes over a detached command; `None` when someone else got there first. Otherwise the
    /// output frame to resume after.
    pub(super) async fn adopt(&self, command: &AgentCommand) -> Option<u64> {
        let adopted = update!(
            AgentCommand::query()
                .filter(AgentCommand::id.eq(command.id) & AgentCommand::owner.is_null())
        {
            owner: Some(self.owner.as_str()),
            lease_until: Some(lease_deadline()),
            updated_at: laravel::now(),
        })
        .await;
        if !matches!(adopted, Ok(1)) {
            return None;
        }
        if let Some(seq) = self.registry.output_seq(command.id) {
            return Some(seq);
        }
        // Another panel process stored part of the output; the host's replay replaces it.
        if let Err(error) = store_output(command.id, "").await {
            tracing::warn!(command_id = command.id, %error, "Could not reset command output");
        }
        Some(0)
    }

    pub(super) fn record_output(&mut self, id: u64, text: &str, seq: u64) -> usize {
        if seq > 0 {
            self.registry.record_output_seq(id, seq);
        }
        let pending = self.output.entry(id).or_default();
        pending.push_str(text);
        pending.len()
    }

    /// Hands a command that outlives this link back, to be adopted while the lease lasts.
    pub(super) async fn release(&mut self, id: u64) {
        self.running.remove(&id);
        let grace = REATTACH_GRACE.as_secs() as i64;
        let lease: Timestamp = laravel::now().plus(grace.seconds()).into();
        let released = update!(AgentCommand::query().filter(
            AgentCommand::id.eq(id)
                & AgentCommand::owner.eq(self.owner.as_str())
                & AgentCommand::status.is_in(AgentCommandStatus::IN_FLIGHT)
        ) {
            owner: None::<String>,
            lease_until: Some(lease),
            updated_at: laravel::now(),
        })
        .await;
        if let Err(error) = released {
            tracing::warn!(command_id = id, %error, "Could not release the command");
        }
    }

    pub(super) async fn renew_leases(&self) {
        if self.running.is_empty() {
            return;
        }
        let ids: Vec<u64> = self.running.keys().copied().collect();
        let renewed = update!(AgentCommand::query().filter(
            AgentCommand::id.is_in(&ids)
                & AgentCommand::owner.eq(self.owner.as_str())
                & AgentCommand::status.is_in(AgentCommandStatus::IN_FLIGHT)
        ) {
            lease_until: Some(lease_deadline()),
            updated_at: laravel::now(),
        })
        .await;
        if let Err(error) = renewed {
            tracing::warn!(%error, "Could not renew command leases");
        }
    }

    /// Drops the stream of every command whose caller gave up, which makes the host kill it.
    pub(super) async fn stop_cancelled(&mut self, client: &AgentClient) {
        if self.running.is_empty() {
            return;
        }
        let cancelled = match AgentCommand::query()
            .filter(AgentCommand::server_id.eq(self.server.id))
            .filter(AgentCommand::owner.eq(self.owner.as_str()))
            .filter(AgentCommand::status.eq(AgentCommandStatus::Cancelling))
            .get()
            .await
        {
            Ok(cancelled) => cancelled,
            Err(error) => {
                tracing::warn!(server_id = self.server.id, %error, "Could not read cancelled commands");
                return;
            }
        };

        for command in cancelled {
            if let Some(running) = self.running.get(&command.id) {
                running.task.abort();
                if let Some(host_id) = running.host_id.clone() {
                    cancel_on_host(client.clone(), host_id);
                }
            }
            self.finish_command(command.id, 130, Some("Cancelled.".to_string()))
                .await;
        }
    }

    /// The row, while this link still owns it and it has not finished.
    async fn owned_command(&self, id: u64) -> Option<AgentCommand> {
        AgentCommand::query()
            .filter(AgentCommand::id.eq(id) & AgentCommand::owner.eq(self.owner.as_str()))
            .filter(AgentCommand::status.is_in(AgentCommandStatus::IN_FLIGHT))
            .first()
            .await
            .ok()
            .flatten()
    }

    pub(super) async fn flush_output(&mut self) {
        for (id, chunk) in std::mem::take(&mut self.output) {
            let Some(command) = self.owned_command(id).await else {
                continue;
            };
            let output = append_output(Some(&log_files::read(command.log_path.as_deref()).await), &chunk);
            let log_path = match store_output(id, &output).await {
                Ok(path) => path,
                Err(error) => {
                    tracing::warn!(command_id = id, %error, "Could not store command output");
                    continue;
                }
            };
            let status = match command.status {
                AgentCommandStatus::Cancelling => AgentCommandStatus::Cancelling,
                _ => AgentCommandStatus::Running,
            };
            // Matching the status read above keeps a concurrent cancel or expiry from being undone...
            let flushed = update!(AgentCommand::query().filter(
                AgentCommand::id.eq(id)
                    & AgentCommand::owner.eq(self.owner.as_str())
                    & AgentCommand::status.eq(command.status)
            ) {
                status: status,
                log_path: Some(log_path),
                updated_at: laravel::now(),
            })
            .await;
            if let Err(error) = flushed {
                tracing::warn!(command_id = id, %error, "Could not store command output");
            }
        }
    }

    pub(super) async fn finish_command(&mut self, id: u64, exit: i32, error: Option<String>) {
        self.running.remove(&id);
        self.registry.forget_output_seq(id);
        let tail = self.output.remove(&id).unwrap_or_default();
        let Some(command) = self.owned_command(id).await else {
            return;
        };

        let mut output = append_output(Some(&log_files::read(command.log_path.as_deref()).await), &tail);
        if let Some(error) = &error {
            output = append_output(Some(&output), &format!("\n{error}\n"));
        }
        let log_path = match store_output(id, &output).await {
            Ok(path) => Some(path),
            Err(error) => {
                tracing::warn!(command_id = id, %error, "Could not store command output");
                command.log_path.clone()
            }
        };
        let status = if exit == 0 && error.is_none() {
            AgentCommandStatus::Succeeded
        } else {
            AgentCommandStatus::Failed
        };

        let finished = update!(AgentCommand::query().filter(
            AgentCommand::id.eq(id)
                & AgentCommand::owner.eq(self.owner.as_str())
                & AgentCommand::status.is_in(AgentCommandStatus::IN_FLIGHT)
        ) {
            status: status,
            exit_code: Some(exit),
            log_path: log_path,
            finished_at: Some(laravel::now()),
            updated_at: laravel::now(),
        })
        .await;
        if let Err(error) = finished {
            tracing::error!(command_id = id, exit, %error, "Could not record the command result");
        }
        log_watch::touch(&LogKind::AgentCommand.path(id)).await;
    }

    /// `revoked` links leave nothing behind to be rejoined.
    pub(super) async fn finish(&mut self, revoked: bool) {
        self.flush_output().await;
        // A replaced link must also settle its own commands; nothing else will receive their results...
        self.settle_in_flight_commands(revoked).await;

        let _transition = self.registry.transition(self.server.id).await;
        if !self.registry.remove(self.server.id, self.connection.link) {
            return;
        }
        if let Err(error) = self.refresh().await {
            tracing::warn!(server_id = self.server.id, %error, "Could not reread the server");
        }

        let server = &mut self.server;
        let keep_updating = server.agent_status == AgentStatus::Updating;
        let disconnected = update!(server {
            agent_instance_id: None::<String>,
            agent_status: if keep_updating {
                AgentStatus::Updating
            } else {
                AgentStatus::Disconnected
            },
        })
        .await;
        if let Err(error) = disconnected {
            tracing::error!(server_id = self.server.id, %error, "Could not mark the agent disconnected");
        }

        self.announce("disconnected").await;
    }

    async fn settle_in_flight_commands(&mut self, revoked: bool) {
        for (id, running) in std::mem::take(&mut self.running) {
            running.task.abort();
            if running.host_id.is_some() && !revoked {
                self.release(id).await;
            } else {
                self.finish_command(id, 1, Some("Agent disconnected.".to_string()))
                    .await;
            }
        }
    }
}

/// Fire and forget: a host that cannot be reached kills the command at its own deadline.
pub(super) fn cancel_on_host(client: AgentClient, command_id: String) {
    tokio::spawn(async move {
        let _ = client.cancel_exec(CancelExecRequest { command_id }).await;
    });
}

fn lease_deadline() -> Timestamp {
    laravel::now().plus(COMMAND_LEASE_SECONDS.seconds()).into()
}

/// How long one node's reading counts towards a Swarm service's total.
const NODE_SAMPLE_TTL: Duration = Duration::from_secs(45);

/// CPU, memory used and memory limit.
type Usage = (f64, u64, u64);

/// Records the usage one server reports. A standalone service takes it from its own server only; a
/// Swarm service or STACK is the sum over the nodes of its cluster, each reporting separately.
pub async fn store_service_stats(server_id: u64, containers: &[ContainerStat]) -> laravel::Result<()> {
    let Some(server) = Server::find(server_id).await? else {
        return Ok(());
    };
    let mut nodes = vec![server.id];
    if let Some(cluster) = &server.swarm_cluster_id {
        let peers = server.accessible_peers().await?;
        nodes.extend(
            peers
                .iter()
                .filter(|peer| peer.id != server.id && peer.swarm_cluster_id.as_ref() == Some(cluster))
                .map(|peer| peer.id),
        );
    }
    let stats = aggregate_service_stats(containers);
    let services = Service::query().filter(Service::server_id.is_in(&nodes)).get().await?;

    for mut service in services {
        let own = stats
            .iter()
            .find(|stat| stat.service_id == service.id)
            .map(|stat| (stat.cpu_percent, stat.mem_used, stat.mem_limit));
        let usage = if runs_tasks(&service) {
            cluster_usage(service.id, server_id, own, &nodes).await?
        } else if service.server_id == Some(server_id) {
            own
        } else {
            continue;
        };
        match usage {
            Some((cpu_percent, mem_used, mem_limit)) => {
                update!(service {
                    stats_cpu_percent: Some(cpu_percent),
                    stats_mem_used: Some(clamp(mem_used)),
                    stats_mem_limit: Some(clamp(mem_limit)),
                    stats_at: Some(laravel::now()),
                })
                .await?;
            }
            None if service.stats_at.is_some() => {
                update!(service {
                    stats_cpu_percent: None::<f64>,
                    stats_mem_used: None::<i64>,
                    stats_mem_limit: None::<i64>,
                    stats_at: None::<laravel::time::Timestamp>,
                })
                .await?;
            }
            None => {}
        }
    }
    Ok(())
}

async fn cluster_usage(
    service_id: u64,
    reporting: u64,
    own: Option<Usage>,
    nodes: &[u64],
) -> laravel::Result<Option<Usage>> {
    let key = |node: u64| format!("service-stats:{service_id}:{node}");
    match own {
        Some(usage) => cache::put(&key(reporting), &usage, NODE_SAMPLE_TTL).await?,
        None => {
            cache::forget(&key(reporting)).await?;
        }
    }
    let mut total: Option<Usage> = None;
    for node in nodes {
        let sample = if *node == reporting {
            own
        } else {
            cache::get::<Usage>(&key(*node)).await?
        };
        if let Some((cpu, used, limit)) = sample {
            let sum = total.get_or_insert((0.0, 0, 0));
            *sum = (sum.0 + cpu, sum.1 + used, sum.2 + limit);
        }
    }
    Ok(total)
}

/// The panel service a container belongs to.
pub(crate) fn service_id_of(name: &str, compose_project: Option<&str>) -> Option<u64> {
    name.strip_prefix("openoxide-svc-")
        .and_then(|_| crate::services::server::containers::panel_service_id(name))
        .or_else(|| compose_project?.parse().ok())
        .or_else(|| stack_task_service_id(name))
}

/// A STACK's task container is named `{service id}_{member}.{slot}.{task id}`.
fn stack_task_service_id(name: &str) -> Option<u64> {
    let (id, task) = name.split_once('_')?;
    task.contains('.').then(|| id.parse().ok()).flatten()
}

/// Sums container usage per service: `openoxide-svc-{id}` for apps and databases,
/// or the compose project (`{id}`) the container belongs to.
pub fn aggregate_service_stats(containers: &[ContainerStat]) -> Vec<ServiceStat> {
    let mut totals: Vec<ServiceStat> = Vec::new();
    for container in containers {
        let Some(service_id) = service_id_of(&container.name, container.compose_project.as_deref()) else {
            continue;
        };

        match totals.iter_mut().find(|t| t.service_id == service_id) {
            Some(total) => {
                total.cpu_percent += container.cpu_percent;
                total.mem_used += container.mem_used;
                total.mem_limit += container.mem_limit;
            }
            None => totals.push(ServiceStat {
                service_id,
                cpu_percent: container.cpu_percent,
                mem_used: container.mem_used,
                mem_limit: container.mem_limit,
            }),
        }
    }
    totals
}

/// Pushes the sample to every page subscribed to the server's channel.
pub async fn broadcast_metrics(server_id: u64, metrics: &Metrics) {
    let _ = ServerMetricsUpdated {
        server_id,
        cpu_percent: metrics.cpu_percent,
        mem_used: metrics.mem_used,
        mem_total: metrics.mem_total,
        disk_used: metrics.disk_used,
        disk_total: metrics.disk_total,
        load1: metrics.load1,
        containers_running: metrics.containers_running,
        net_rx: metrics.net_rx,
        net_tx: metrics.net_tx,
        recorded_at: laravel::now().to_string(),
    }
    .dispatch()
    .await;
}

/// The history row; callers throttle it to `METRIC_ROW_EVERY`.
pub async fn store_metrics(server_id: u64, metrics: &Metrics) -> laravel::Result<ServerMetric> {
    let now = laravel::now().timestamp();
    let previous = ServerMetric::query()
        .filter(ServerMetric::server_id.eq(server_id) & ServerMetric::resolution.eq(Resolution::OneMinute))
        .order_by(ServerMetric::recorded_at.desc())
        .first()
        .await?;
    let rates = previous.map(|previous| {
        let seconds = now.as_second() - previous.recorded_at.as_second();
        // A zero counter was never read (SSH samples have none), so there is nothing to compare with.
        let since = |value: u64, before: i64| match u64::try_from(before) {
            Ok(before) if before > 0 => history::rate(value, before, seconds),
            _ => 0.0,
        };
        (
            since(metrics.net_rx, previous.net_rx),
            since(metrics.net_tx, previous.net_tx),
        )
    });
    let (net_rx_rate, net_tx_rate) = rates.unwrap_or_default();

    create!(ServerMetric {
        server_id,
        cpu_percent: metrics.cpu_percent,
        mem_used: clamp(metrics.mem_used),
        mem_total: clamp(metrics.mem_total),
        disk_used: clamp(metrics.disk_used),
        disk_total: clamp(metrics.disk_total),
        load1: metrics.load1,
        net_rx: clamp(metrics.net_rx),
        net_tx: clamp(metrics.net_tx),
        containers_running: i32::try_from(metrics.containers_running).unwrap_or(i32::MAX),
        recorded_at: now,
        cpu_max: metrics.cpu_percent,
        mem_used_max: clamp(metrics.mem_used),
        net_rx_rate: net_rx_rate,
        net_tx_rate: net_tx_rate,
    })
    .await
}

/// How often a sample becomes a history row, however often samples arrive.
pub const METRIC_ROW_INTERVAL: Duration = METRIC_ROW_EVERY;

pub(super) fn clamp(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Writes a command's output file and returns the path to record on its row.
async fn store_output(id: u64, output: &str) -> std::io::Result<String> {
    let path = LogKind::AgentCommand.path(id);
    log_files::write(&path, output).await?;
    Ok(path)
}

/// Starts a stored output whose head was cut off, followed by the number of bytes lost and `]`.
const TRUNCATED_PREFIX: &str = "[openoxide: output truncated, earlier bytes dropped: ";

/// The number of bytes cut from the start of a stored output, and the text that was kept.
pub fn split_truncated(output: &str) -> (u64, &str) {
    output
        .strip_prefix(TRUNCATED_PREFIX)
        .and_then(|rest| rest.split_once("]\n"))
        .and_then(|(dropped, kept)| Some((dropped.parse().ok()?, kept)))
        .unwrap_or((0, output))
}

/// Appends to a stored output, keeping its last `MAX_OUTPUT_BYTES` and saying so when it had to cut.
pub fn append_output(existing: Option<&str>, chunk: &str) -> String {
    let (mut dropped, existing) = split_truncated(existing.unwrap_or_default());
    let mut output = String::with_capacity(existing.len() + chunk.len());
    output.push_str(existing);
    output.push_str(chunk);

    if output.len() > MAX_OUTPUT_BYTES {
        let mut cut = output.len() - MAX_OUTPUT_BYTES;
        while !output.is_char_boundary(cut) {
            cut += 1;
        }
        output.drain(..cut);
        dropped += cut as u64;
    }
    if dropped > 0 {
        output.insert_str(0, &format!("{TRUNCATED_PREFIX}{dropped}]\n"));
    }
    output
}

#[cfg(test)]
#[path = "session_test.rs"]
mod tests;
