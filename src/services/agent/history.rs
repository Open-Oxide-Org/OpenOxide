//! Metric history. A current host keeps its own and is asked for it on demand. The panel's tables
//! hold only servers reached over SSH or through an older host: rates from cumulative counters,
//! per-container samples, roll-ups into coarser tiers and tiered pruning.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::time::Duration;

use agent_grpc::Code;
use agent_grpc::v1::{
    ContainerHistoryPoint, GetMetricsHistoryRequest, GetMetricsHistoryResponse, MetricsRange, ServerHistoryPoint,
};
use laravel::cache;
use laravel::db::{self, values};
use laravel::model::create;
use laravel::time::{Timestamp, ToSpan};
use serde::Serialize;
use tokio::time::timeout;

use super::registry::AgentRegistry;
use super::seconds_ago;
use super::session::{clamp, service_id_of};
use super::types::{ContainerStat, compose_project};
use crate::models::{ContainerMetric, MetricRange, Resolution, Server, ServerMetric};

const CONTAINER_ROW_EVERY_SECONDS: i64 = 60;
const PRUNE_CHUNK: u64 = 1000;
const INSERT_CHUNK: usize = 500;
/// A page waits this long for a host before it shows no history.
const HOST_TIMEOUT: Duration = Duration::from_secs(5);
/// A week of a few thousand containers; tonic's own limit is 4 MiB.
const HOST_ANSWER_LIMIT: usize = 32 << 20;

/// Bytes per second between two readings of a counter; a counter that went back was reset.
pub fn rate(now: u64, before: u64, seconds: i64) -> f64 {
    if seconds <= 0 {
        return 0.0;
    }
    now.saturating_sub(before) as f64 / seconds as f64
}

/// One charted sample of a server, read from the host or from the panel's own rows.
#[derive(Clone, Debug, Serialize)]
pub struct ServerSample {
    pub cpu_percent: f64,
    pub cpu_max: f64,
    pub mem_used: i64,
    pub mem_used_max: i64,
    pub mem_total: i64,
    pub disk_used: i64,
    pub disk_total: i64,
    pub load1: f64,
    pub net_rx: i64,
    pub net_tx: i64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub containers_running: i32,
    pub recorded_at: Timestamp,
}

impl From<ServerMetric> for ServerSample {
    fn from(row: ServerMetric) -> Self {
        Self {
            cpu_percent: row.cpu_percent,
            cpu_max: row.cpu_max,
            mem_used: row.mem_used,
            mem_used_max: row.mem_used_max,
            mem_total: row.mem_total,
            disk_used: row.disk_used,
            disk_total: row.disk_total,
            load1: row.load1,
            net_rx: row.net_rx,
            net_tx: row.net_tx,
            net_rx_rate: row.net_rx_rate,
            net_tx_rate: row.net_tx_rate,
            containers_running: row.containers_running,
            recorded_at: row.recorded_at,
        }
    }
}

impl ServerSample {
    fn from_host(point: &ServerHistoryPoint) -> Option<Self> {
        Some(Self {
            cpu_percent: point.cpu_percent,
            cpu_max: point.cpu_max,
            mem_used: clamp(point.mem_used),
            mem_used_max: clamp(point.mem_used_max),
            mem_total: clamp(point.mem_total),
            disk_used: clamp(point.disk_used),
            disk_total: clamp(point.disk_total),
            load1: point.load1,
            net_rx: clamp(point.net_rx),
            net_tx: clamp(point.net_tx),
            net_rx_rate: point.net_rx_rate,
            net_tx_rate: point.net_tx_rate,
            containers_running: i32::try_from(point.containers_running).unwrap_or(i32::MAX),
            recorded_at: Timestamp::from_second(point.timestamp).ok()?,
        })
    }
}

/// One charted sample of a container.
#[derive(Clone, Debug, Serialize)]
pub struct ContainerSample {
    pub name: String,
    pub service_id: Option<u64>,
    pub cpu: f64,
    pub cpu_max: f64,
    pub mem_used: i64,
    pub mem_max: i64,
    pub mem_limit: i64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub block_read_rate: f64,
    pub block_write_rate: f64,
    pub recorded_at: Timestamp,
}

impl From<ContainerMetric> for ContainerSample {
    fn from(row: ContainerMetric) -> Self {
        Self {
            name: row.name,
            service_id: row.service_id,
            cpu: row.cpu,
            cpu_max: row.cpu_max,
            mem_used: row.mem_used,
            mem_max: row.mem_max,
            mem_limit: row.mem_limit,
            net_rx_rate: row.net_rx_rate,
            net_tx_rate: row.net_tx_rate,
            block_read_rate: row.block_read_rate,
            block_write_rate: row.block_write_rate,
            recorded_at: row.recorded_at,
        }
    }
}

impl ContainerSample {
    fn from_host(name: &str, point: &ContainerHistoryPoint) -> Option<Self> {
        Some(Self {
            name: name.to_string(),
            service_id: service_id_of(name, compose_project(name)),
            cpu: point.cpu_percent,
            cpu_max: point.cpu_max,
            mem_used: clamp(point.mem_used),
            mem_max: clamp(point.mem_max),
            mem_limit: clamp(point.mem_limit),
            net_rx_rate: point.net_rx_rate,
            net_tx_rate: point.net_tx_rate,
            block_read_rate: point.block_read_rate,
            block_write_rate: point.block_write_rate,
            recorded_at: Timestamp::from_second(point.timestamp).ok()?,
        })
    }
}

pub struct History<T> {
    /// Oldest first.
    pub samples: Vec<T>,
    /// `false` while the host that keeps the history cannot be asked.
    pub available: bool,
}

/// What the host answered when asked for the history it keeps.
enum HostHistory {
    Kept(GetMetricsHistoryResponse),
    /// No agent, or one that predates the RPC: the panel's rows are the whole history.
    NotKept,
    Unreachable,
}

async fn ask_host(
    registry: &AgentRegistry,
    server: &Server,
    range: MetricRange,
    include_containers: bool,
) -> HostHistory {
    let Some(client) = registry.grpc_client(server.id) else {
        return match server.agent_version {
            Some(_) => HostHistory::Unreachable,
            None => HostHistory::NotKept,
        };
    };
    let range = match range {
        MetricRange::Hour => MetricsRange::Hour,
        MetricRange::HalfDay => MetricsRange::HalfDay,
        MetricRange::Day => MetricsRange::Day,
        MetricRange::Week => MetricsRange::Week,
    };
    let request = GetMetricsHistoryRequest {
        range: range.into(),
        include_containers,
        include_databases: false,
    };
    let mut client = client.max_decoding_message_size(HOST_ANSWER_LIMIT);
    match timeout(HOST_TIMEOUT, client.get_metrics_history(request)).await {
        Ok(Ok(response)) => HostHistory::Kept(response.into_inner()),
        Ok(Err(status)) if status.code() == Code::Unimplemented => HostHistory::NotKept,
        Ok(Err(error)) => {
            tracing::warn!(server_id = server.id, %error, "Could not read the host's metrics history");
            HostHistory::Unreachable
        }
        Err(_) => {
            tracing::warn!(
                server_id = server.id,
                "The host did not send its metrics history in time"
            );
            HostHistory::Unreachable
        }
    }
}

/// Rows the panel wrote before the host kept its own history fill the time before its first sample.
fn join<T>(mut stored: Vec<T>, host: Vec<T>, at: impl Fn(&T) -> Timestamp) -> Vec<T> {
    if let Some(first) = host.iter().map(&at).min() {
        stored.retain(|row| at(row) < first);
    }
    stored.extend(host);
    stored
}

/// A server's samples: those of `range`, or else the latest `latest` minutes.
pub async fn server_history(
    registry: &AgentRegistry,
    server: &Server,
    range: Option<MetricRange>,
    latest: u64,
) -> laravel::Result<History<ServerSample>> {
    let (stored, host) = tokio::join!(
        stored_server_history(server.id, range, latest),
        ask_host(registry, server, range.unwrap_or(MetricRange::Hour), false),
    );
    let stored = stored?.into_iter().map(ServerSample::from).collect();
    let available = !matches!(host, HostHistory::Unreachable);
    let host = match &host {
        HostHistory::Kept(kept) => kept.server_points.iter().filter_map(ServerSample::from_host).collect(),
        _ => Vec::new(),
    };
    Ok(History {
        samples: join(stored, host, |sample| sample.recorded_at),
        available,
    })
}

async fn stored_server_history(
    server_id: u64,
    range: Option<MetricRange>,
    latest: u64,
) -> laravel::Result<Vec<ServerMetric>> {
    let resolution = range.map_or(Resolution::OneMinute, MetricRange::resolution);
    let mut query = ServerMetric::query()
        .filter(ServerMetric::server_id.eq(server_id))
        .filter(ServerMetric::resolution.eq(resolution))
        .order_by(ServerMetric::recorded_at.desc())
        .order_by(ServerMetric::id.desc());
    query = match range {
        Some(range) => query.filter(ServerMetric::recorded_at.gt(seconds_ago(range.secs()))),
        None => query.limit(latest),
    };
    let mut rows: Vec<ServerMetric> = query.get().await?.into_iter().collect();
    rows.reverse();
    Ok(rows)
}

/// The containers' samples of `range`.
pub async fn container_history(
    registry: &AgentRegistry,
    server: &Server,
    range: MetricRange,
) -> laravel::Result<History<ContainerSample>> {
    let (stored, host) = tokio::join!(
        stored_container_history(server.id, range),
        ask_host(registry, server, range, true),
    );
    let stored = stored?.into_iter().map(ContainerSample::from).collect();
    let available = !matches!(host, HostHistory::Unreachable);
    let host = match &host {
        HostHistory::Kept(kept) => kept
            .container_series
            .iter()
            .flat_map(|series| {
                series
                    .points
                    .iter()
                    .filter_map(|point| ContainerSample::from_host(&series.name, point))
            })
            .collect(),
        _ => Vec::new(),
    };
    Ok(History {
        samples: join(stored, host, |sample| sample.recorded_at),
        available,
    })
}

async fn stored_container_history(server_id: u64, range: MetricRange) -> laravel::Result<Vec<ContainerMetric>> {
    let rows = ContainerMetric::query()
        .filter(ContainerMetric::server_id.eq(server_id))
        .filter(ContainerMetric::resolution.eq(range.resolution()))
        .filter(ContainerMetric::recorded_at.gt(seconds_ago(range.secs())))
        .order_by(ContainerMetric::recorded_at.asc())
        .get()
        .await?;
    Ok(rows.into_iter().collect())
}

#[derive(Clone, Copy)]
struct Counters {
    at: i64,
    net_rx: u64,
    net_tx: u64,
    block_read: u64,
    block_write: u64,
}

/// Writes one row a minute for every container of one server. Usage samples arrive more often.
#[derive(Default)]
pub struct ContainerRecorder {
    written: Option<i64>,
    previous: HashMap<String, Counters>,
}

impl ContainerRecorder {
    pub async fn record(&mut self, server_id: u64, stats: &[ContainerStat], at: Timestamp) -> laravel::Result<()> {
        let now = at.as_second();
        if self
            .written
            .is_some_and(|written| now - written < CONTAINER_ROW_EVERY_SECONDS)
        {
            return Ok(());
        }
        let current: HashMap<String, Counters> = stats
            .iter()
            .map(|stat| {
                let counters = Counters {
                    at: now,
                    net_rx: stat.net_rx,
                    net_tx: stat.net_tx,
                    block_read: stat.block_read,
                    block_write: stat.block_write,
                };
                (stat.name.clone(), counters)
            })
            .collect();
        let rows: Vec<_> = stats
            .iter()
            .map(|stat| {
                let before = self.previous.get(&stat.name);
                let per_second = |now_value: u64, field: fn(&Counters) -> u64| {
                    before.map_or(0.0, |before| rate(now_value, field(before), now - before.at))
                };
                values! {
                    server_id: server_id,
                    service_id: service_id_of(&stat.name, stat.compose_project.as_deref()),
                    name: stat.name.as_str(),
                    resolution: Resolution::OneMinute,
                    cpu: stat.cpu_percent,
                    cpu_max: stat.cpu_percent,
                    mem_used: clamp(stat.mem_used),
                    mem_max: clamp(stat.mem_used),
                    mem_limit: clamp(stat.mem_limit),
                    net_rx_rate: per_second(stat.net_rx, |c| c.net_rx),
                    net_tx_rate: per_second(stat.net_tx, |c| c.net_tx),
                    block_read_rate: per_second(stat.block_read, |c| c.block_read),
                    block_write_rate: per_second(stat.block_write, |c| c.block_write),
                    recorded_at: at,
                }
            })
            .collect();
        let mut rows = rows.into_iter().peekable();
        while rows.peek().is_some() {
            let chunk: Vec<_> = rows.by_ref().take(INSERT_CHUNK).collect();
            db::table("container_metrics").insert(chunk).await?;
        }
        self.previous = current;
        self.written = Some(now);
        Ok(())
    }
}

/// Averages every finished interval that has no row yet. `false` when another run holds the lock.
pub async fn roll_up() -> laravel::Result<bool> {
    let lock = cache::lock("metrics.roll-up", 5.minutes())?;
    if !lock.acquire().await? {
        return Ok(false);
    }
    let result = roll_up_all().await;
    lock.release().await?;
    result.map(|()| true)
}

async fn roll_up_all() -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    for server in Server::query().get().await? {
        for tier in Resolution::ALL {
            let Some((source, minimum)) = tier.source() else {
                continue;
            };
            let window = Window { tier, minimum, now };
            roll_up_server(server.id, source, &window).await?;
            roll_up_containers(server.id, source, &window).await?;
        }
    }
    Ok(())
}

struct Window {
    tier: Resolution,
    minimum: usize,
    now: i64,
}

impl Window {
    /// Rows grouped by key and interval, for the finished intervals after each key's newest row.
    /// An interval covers `(end - period, end]`.
    fn due<'a, K: Clone + Eq + Hash + Ord, T>(
        &self,
        rows: &'a [T],
        done: &HashMap<K, i64>,
        key: impl Fn(&T) -> K,
        at: impl Fn(&T) -> i64,
    ) -> impl Iterator<Item = (K, i64, Vec<&'a T>)> {
        let period = self.tier.period_secs() as i64;
        let mut intervals: BTreeMap<(K, i64), Vec<&T>> = BTreeMap::new();
        for row in rows {
            let end = (at(row) + period - 1).div_euclid(period) * period;
            let key = key(row);
            if end < self.now && done.get(&key).is_none_or(|done| end > *done) {
                intervals.entry((key, end)).or_default().push(row);
            }
        }
        let minimum = self.minimum;
        intervals
            .into_iter()
            .filter(move |(_, rows)| rows.len() >= minimum)
            .map(|((key, end), rows)| (key, end, rows))
    }
}

async fn roll_up_server(server_id: u64, source: Resolution, window: &Window) -> laravel::Result<()> {
    let newest = ServerMetric::query()
        .filter(ServerMetric::server_id.eq(server_id) & ServerMetric::resolution.eq(window.tier))
        .order_by(ServerMetric::recorded_at.desc())
        .first()
        .await?;
    let done: HashMap<u64, i64> = newest
        .iter()
        .map(|row| (server_id, row.recorded_at.as_second()))
        .collect();
    let rows: Vec<ServerMetric> = ServerMetric::query()
        .filter(ServerMetric::server_id.eq(server_id) & ServerMetric::resolution.eq(source))
        .order_by(ServerMetric::recorded_at.asc())
        .get()
        .await?
        .into_iter()
        .collect();

    for (_, end, rows) in window.due(&rows, &done, |row| row.server_id, |row| row.recorded_at.as_second()) {
        let Some(last) = rows.last() else { continue };
        let count = rows.len() as f64;
        let average = |field: fn(&ServerMetric) -> f64| rows.iter().map(|row| field(row)).sum::<f64>() / count;
        let cpu_max = rows.iter().map(|row| row.cpu_max.max(row.cpu_percent));
        let mem_max = rows.iter().map(|row| row.mem_used_max.max(row.mem_used));
        create!(ServerMetric {
            server_id,
            resolution: window.tier,
            cpu_percent: average(|row| row.cpu_percent),
            cpu_max: cpu_max.fold(0.0, f64::max),
            mem_used: average(|row| row.mem_used as f64) as i64,
            mem_used_max: mem_max.max().unwrap_or(0),
            mem_total: last.mem_total,
            disk_used: last.disk_used,
            disk_total: last.disk_total,
            load1: average(|row| row.load1),
            net_rx: last.net_rx,
            net_tx: last.net_tx,
            net_rx_rate: average(|row| row.net_rx_rate),
            net_tx_rate: average(|row| row.net_tx_rate),
            containers_running: last.containers_running,
            recorded_at: Timestamp::from_second(end).map_err(|error| laravel::Error::msg(error.to_string()))?,
        })
        .await?;
    }
    Ok(())
}

async fn roll_up_containers(server_id: u64, source: Resolution, window: &Window) -> laravel::Result<()> {
    let of = |resolution| {
        ContainerMetric::query()
            .filter(ContainerMetric::server_id.eq(server_id) & ContainerMetric::resolution.eq(resolution))
            .order_by(ContainerMetric::recorded_at.asc())
    };
    // Ascending, so each name keeps its newest time.
    let done: HashMap<String, i64> = of(window.tier)
        .get()
        .await?
        .into_iter()
        .map(|row| (row.name, row.recorded_at.as_second()))
        .collect();
    let rows: Vec<ContainerMetric> = of(source).get().await?.into_iter().collect();

    for (name, end, rows) in window.due(&rows, &done, |row| row.name.clone(), |row| row.recorded_at.as_second()) {
        let Some(last) = rows.last() else { continue };
        let count = rows.len() as f64;
        let average = |field: fn(&ContainerMetric) -> f64| rows.iter().map(|row| field(row)).sum::<f64>() / count;
        create!(ContainerMetric {
            server_id,
            service_id: last.service_id,
            name: name,
            resolution: window.tier,
            cpu: average(|row| row.cpu),
            cpu_max: rows.iter().map(|row| row.cpu_max).fold(0.0, f64::max),
            mem_used: average(|row| row.mem_used as f64) as i64,
            mem_max: rows.iter().map(|row| row.mem_max).max().unwrap_or(0),
            mem_limit: last.mem_limit,
            net_rx_rate: average(|row| row.net_rx_rate),
            net_tx_rate: average(|row| row.net_tx_rate),
            block_read_rate: average(|row| row.block_read_rate),
            block_write_rate: average(|row| row.block_write_rate),
            recorded_at: Timestamp::from_second(end).map_err(|error| laravel::Error::msg(error.to_string()))?,
        })
        .await?;
    }
    Ok(())
}

/// Deletes rows past their tier's retention, which `cap_secs` can only shorten.
pub async fn prune(cap_secs: u64) -> laravel::Result<()> {
    for tier in Resolution::ALL {
        let cutoff = seconds_ago(tier.retention_secs().min(cap_secs));
        loop {
            let deleted = ServerMetric::query()
                .filter(ServerMetric::resolution.eq(tier) & ServerMetric::recorded_at.lt(cutoff))
                .order_by(ServerMetric::recorded_at.asc())
                .limit(PRUNE_CHUNK)
                .delete()
                .await?;
            if deleted == 0 {
                break;
            }
        }
        loop {
            let deleted = ContainerMetric::query()
                .filter(ContainerMetric::resolution.eq(tier) & ContainerMetric::recorded_at.lt(cutoff))
                .order_by(ContainerMetric::recorded_at.asc())
                .limit(PRUNE_CHUNK)
                .delete()
                .await?;
            if deleted == 0 {
                break;
            }
        }
    }
    Ok(())
}
