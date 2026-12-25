//! Feeds the metrics store once a minute, whether or not a panel is connected.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use agent_grpc::v1::{ContainerHistoryPoint, ServerHistoryPoint, ServerMetricPoint};
use wasm_monitor::docker_stats::{Container, Reading};

use crate::capabilities::{docker, exec::Policy};
use crate::db_metrics::{self, Poller, discovery};
use crate::metrics::Sampler;
use crate::metrics_store::{DatabaseSample, MetricsStore};

const RECORD_EVERY: Duration = Duration::from_secs(60);
/// How long after a failed open the store is tried again.
pub const REOPEN_EVERY: Duration = Duration::from_secs(60);
/// A slow Docker costs samples, never the next minute.
const DOCKER_TIMEOUT: Duration = Duration::from_secs(45);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
/// Containers read at once; each read has its own few-second limit.
const PARALLEL_READINGS: usize = 6;

pub struct Recorder {
    store: Arc<MetricsStore>,
    policy: Policy,
    sampler: Sampler,
    previous: Option<(Instant, HashMap<String, Reading>)>,
    databases: Poller,
}

/// Opens the store at `path` on the recorder's thread, trying again until the disk allows it, then
/// publishes it in `history` and records into it.
pub fn keep(
    path: PathBuf,
    policy: Policy,
    root: PathBuf,
    history: Arc<OnceLock<Arc<MetricsStore>>>,
    retry: Duration,
) -> std::io::Result<()> {
    let mut opened = open(&path);
    // Published before returning when possible, so the first caller already sees it.
    if let Ok(store) = &opened {
        let _ = history.set(store.clone());
    } else if let Err(error) = &opened {
        tracing::warn!(path = %path.display(), %error, "metrics history is off until the store opens");
    }
    std::thread::Builder::new().name("metrics".into()).spawn(move || {
        let store = loop {
            match opened {
                Ok(store) => break store,
                Err(_) => std::thread::sleep(retry),
            }
            opened = open(&path);
        };
        let _ = history.set(store.clone());
        Recorder::new(store, policy, &root).run();
    })?;
    Ok(())
}

fn open(path: &Path) -> rusqlite::Result<Arc<MetricsStore>> {
    MetricsStore::open(path).map(Arc::new)
}

/// What Docker listed and how much each container was using.
#[derive(Default)]
struct Containers {
    socket: String,
    listed: Vec<Container>,
    readings: HashMap<String, Reading>,
}

impl Recorder {
    /// `root` is `/` on a real host.
    pub fn new(store: Arc<MetricsStore>, policy: Policy, root: &Path) -> Self {
        Self {
            store,
            policy,
            sampler: Sampler::new(root),
            previous: None,
            databases: Poller::default(),
        }
    }

    /// Records for the life of the process on a thread of its own: `/proc`, Docker and SQLite all block.
    pub fn spawn(mut self) -> std::io::Result<()> {
        std::thread::Builder::new()
            .name("metrics".into())
            .spawn(move || self.run())?;
        Ok(())
    }

    fn run(&mut self) -> ! {
        loop {
            let started = Instant::now();
            if let Err(error) = self.record() {
                tracing::warn!(%error, "could not record metrics");
            }
            std::thread::sleep(RECORD_EVERY.saturating_sub(started.elapsed()));
        }
    }

    /// Stores usage since the previous call. The first call only takes the readings to compare with.
    pub fn record(&mut self) -> Result<(), String> {
        let point = self.sampler.sample().map_err(|status| status.message().to_string())?;
        let at = Instant::now();
        let containers = self.containers().unwrap_or_else(|error| {
            tracing::debug!(%error, "could not read container usage");
            Containers::default()
        });
        let databases = self.databases(&containers, point.timestamp);
        let previous = self.previous.replace((at, containers.readings));
        let (Some((earlier, before)), Some((_, readings))) = (previous, &self.previous) else {
            return Ok(());
        };
        let seconds = at.duration_since(earlier).as_secs_f64();
        let containers: Vec<_> = readings
            .values()
            .map(|now| {
                let point = container_point(point.timestamp, now, before.get(&now.name), seconds);
                (now.name.clone(), point)
            })
            .collect();
        self.store
            .record_all(&server_point(&point, containers.len()), &containers, &databases)
            .map_err(|error| error.to_string())
    }

    /// Database metrics are extra: whatever goes wrong costs them, never the host's own sample.
    fn databases(&mut self, containers: &Containers, timestamp: i64) -> Vec<DatabaseSample> {
        let deadline = Instant::now() + DISCOVERY_TIMEOUT;
        let found = discovery::discover(&self.policy, &containers.socket, &containers.listed, deadline);
        if found.is_empty() {
            return Vec::new();
        }
        let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(error) => {
                tracing::warn!(%error, "could not read database metrics");
                return Vec::new();
            }
        };
        runtime
            .block_on(self.databases.poll(found, timestamp))
            .into_iter()
            .map(|polled| {
                if polled.point.is_none() {
                    tracing::debug!(container = %polled.name, status = ?polled.status, "no database metrics");
                }
                DatabaseSample {
                    engine: db_metrics::engine_code(polled.engine),
                    status: polled.status,
                    name: polled.name,
                    point: polled.point,
                }
            })
            .collect()
    }

    fn containers(&self) -> Result<Containers, String> {
        let deadline = Instant::now() + DOCKER_TIMEOUT;
        let (socket, listed) = docker::list(&self.policy, false, deadline, &|| false).map_err(|e| e.to_string())?;
        // Several at once, so a few hung containers cannot use up the whole budget.
        let next = AtomicUsize::new(0);
        let read_some = || {
            let mut readings = Vec::new();
            while let Some(container) = listed.get(next.fetch_add(1, Ordering::Relaxed)) {
                match docker::reading(&self.policy, &socket, container, deadline) {
                    Ok(Some(reading)) => readings.push((reading.name.clone(), reading)),
                    Ok(None) => {}
                    Err(error) => tracing::debug!(container = %container.id, %error, "could not read container usage"),
                }
            }
            readings
        };
        let readings = crate::parallel::run(PARALLEL_READINGS.min(listed.len()), read_some)
            .into_iter()
            .flatten()
            .collect::<HashMap<_, _>>();
        Ok(Containers {
            socket,
            listed,
            readings,
        })
    }
}

fn server_point(point: &ServerMetricPoint, containers: usize) -> ServerHistoryPoint {
    let bytes = |gb: f64| (gb * 1e9) as u64;
    ServerHistoryPoint {
        timestamp: point.timestamp,
        cpu_percent: point.cpu,
        cpu_max: point.cpu,
        mem_used: bytes(point.mem_used_gb),
        mem_used_max: bytes(point.mem_used_gb),
        mem_total: bytes(point.mem_total_gb),
        disk_used: bytes(point.disk_used_gb),
        disk_total: bytes(point.disk_total_gb),
        load1: point.load1,
        net_rx: point.network_in as u64,
        net_tx: point.network_out as u64,
        net_rx_rate: point.net_rx_rate,
        net_tx_rate: point.net_tx_rate,
        containers_running: u32::try_from(containers).unwrap_or(u32::MAX),
    }
}

/// A container without an earlier reading reports no rates yet.
fn container_point(timestamp: i64, now: &Reading, before: Option<&Reading>, seconds: f64) -> ContainerHistoryPoint {
    let rate = |counter: fn(&Reading) -> u64| match before {
        // A counter that went back was reset.
        Some(before) if seconds > 0.0 => counter(now).saturating_sub(counter(before)) as f64 / seconds,
        _ => 0.0,
    };
    let cpu = before.map_or(0.0, |before| now.cpu_percent_since(before));
    ContainerHistoryPoint {
        timestamp,
        cpu_percent: cpu,
        cpu_max: cpu,
        mem_used: now.mem_used,
        mem_max: now.mem_used,
        mem_limit: now.mem_limit,
        net_rx_rate: rate(|r| r.net_rx),
        net_tx_rate: rate(|r| r.net_tx),
        block_read_rate: rate(|r| r.block_read),
        block_write_rate: rate(|r| r.block_write),
    }
}
