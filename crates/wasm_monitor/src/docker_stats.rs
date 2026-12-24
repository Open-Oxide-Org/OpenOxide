use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Container {
    pub id: String,
    pub names: Vec<String>,
    #[serde(default)]
    pub state: Option<String>,
    /// Human text such as `Up 2 hours (healthy)`.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub health: Option<HealthReport>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct HealthReport {
    pub status: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContainerState {
    Created,
    Running,
    Paused,
    Restarting,
    Removing,
    Exited,
    Dead,
}

impl ContainerState {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_value(text.into()).ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContainerHealth {
    Starting,
    Healthy,
    Unhealthy,
}

impl ContainerHealth {
    /// Docker reports `none` for a container without a health check.
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_value(text.into()).ok()
    }
}

/// What a stats line says about a container besides its usage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Details {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<ContainerState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<ContainerHealth>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restart_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
}

/// Raw readings of one container. CPU, network and block figures are cumulative.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub name: String,
    pub cpu_total: u64,
    pub cpu_system: u64,
    pub cores: u64,
    pub mem_used: u64,
    pub mem_limit: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub block_read: u64,
    pub block_write: u64,
}

impl Reading {
    /// Percent of one core used since `earlier`, so several busy cores exceed 100.
    pub fn cpu_percent_since(&self, earlier: &Self) -> f64 {
        cpu_percent(
            (self.cpu_total, self.cpu_system),
            (earlier.cpu_total, earlier.cpu_system),
            self.cores,
        )
    }
}

/// `now` and `before` are `(container, host)` CPU time.
fn cpu_percent(now: (u64, u64), before: (u64, u64), cores: u64) -> f64 {
    let system = now.1.saturating_sub(before.1);
    if before.1 == 0 || system == 0 {
        return 0.0;
    }
    now.0.saturating_sub(before.0) as f64 / system as f64 * cores as f64 * 100.0
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Stats {
    name: Option<String>,
    cpu_stats: Cpu,
    precpu_stats: Cpu,
    memory_stats: Memory,
    networks: Option<BTreeMap<String, Interface>>,
    blkio_stats: BlockIo,
    pids_stats: Pids,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Cpu {
    cpu_usage: CpuUsage,
    system_cpu_usage: u64,
    online_cpus: u64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CpuUsage {
    total_usage: u64,
    percpu_usage: Option<Vec<u64>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Memory {
    usage: u64,
    limit: u64,
    stats: Option<MemoryCache>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct MemoryCache {
    total_inactive_file: Option<u64>,
    inactive_file: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Interface {
    rx_bytes: u64,
    tx_bytes: u64,
}

#[derive(Default, Deserialize)]
struct BlockIo {
    io_service_bytes_recursive: Option<Vec<BlockDevice>>,
}

#[derive(Deserialize)]
struct BlockDevice {
    op: String,
    value: u64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Pids {
    current: u64,
}

#[derive(Serialize)]
struct StatsLine<'a> {
    #[serde(rename = "ID")]
    id: &'a str,
    #[serde(rename = "Container")]
    container: &'a str,
    #[serde(rename = "Name")]
    name: &'a str,
    #[serde(rename = "CPUPerc")]
    cpu: String,
    #[serde(rename = "MemUsage")]
    memory: String,
    #[serde(rename = "MemPerc")]
    memory_percent: String,
    #[serde(rename = "NetIO")]
    network: String,
    #[serde(rename = "BlockIO")]
    block: String,
    #[serde(rename = "PIDs")]
    pids: String,
    #[serde(flatten)]
    details: &'a Details,
}

impl Container {
    /// State and health as the container list reports them.
    pub fn details(&self) -> Details {
        let from_status = || {
            let status = self.status.as_deref()?;
            let inside = status.rsplit_once('(')?.1.strip_suffix(')')?;
            ContainerHealth::parse(inside.strip_prefix("health: ").unwrap_or(inside))
        };
        Details {
            state: self.state.as_deref().and_then(ContainerState::parse),
            health: self
                .health
                .as_ref()
                .and_then(|health| ContainerHealth::parse(&health.status))
                .or_else(from_status),
            ..Details::default()
        }
    }

    pub fn stats_path(&self) -> Result<String, String> {
        if self.id.is_empty() || !self.id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("Docker returned an invalid container ID".into());
        }
        Ok(format!("/containers/{}/stats?stream=false", self.id))
    }

    pub fn stats_stream_path(&self) -> Result<String, String> {
        Ok(self.stats_path()?.replace("stream=false", "stream=true"))
    }

    /// One line of the streaming endpoint. A socket's first sample has no earlier CPU reading, and a
    /// stopped container reports none at all; neither is a measurement.
    pub fn stream_line(&self, body: &[u8], details: &Details) -> Result<Option<String>, String> {
        let stats: Stats = decode(200, false, body)?;
        if stats.precpu_stats.system_cpu_usage == 0 || stats.cpu_stats.system_cpu_usage == 0 {
            return Ok(None);
        }
        self.line(stats, details).map(Some)
    }

    pub fn stats_line(
        &self,
        status: u16,
        truncated: bool,
        body: &[u8],
        details: &Details,
    ) -> Result<Option<String>, String> {
        if status == 404 {
            return Ok(None); // The container disappeared after listing.
        }
        self.line(decode(status, truncated, body)?, details).map(Some)
    }

    /// One immediate reading: unlike `stats_path`, Docker does not wait to sample CPU twice.
    pub fn reading_path(&self) -> Result<String, String> {
        Ok(format!("{}&one-shot=true", self.stats_path()?))
    }

    /// `None` when the container disappeared after listing.
    pub fn reading(&self, status: u16, truncated: bool, body: &[u8]) -> Result<Option<Reading>, String> {
        if status == 404 {
            return Ok(None);
        }
        Ok(Some(self.read(&decode(status, truncated, body)?)))
    }

    /// A `reading` together with its stats line, whose CPU share is the change since `previous`;
    /// without one there is no line yet. `None` when the container disappeared after listing.
    pub fn reading_line(
        &self,
        status: u16,
        truncated: bool,
        body: &[u8],
        details: &Details,
        previous: Option<&Reading>,
    ) -> Result<Option<(Reading, Option<String>)>, String> {
        if status == 404 {
            return Ok(None);
        }
        let mut stats: Stats = decode(status, truncated, body)?;
        let reading = self.read(&stats);
        let line = match previous {
            Some(previous) => {
                stats.precpu_stats.cpu_usage.total_usage = previous.cpu_total;
                stats.precpu_stats.system_cpu_usage = previous.cpu_system;
                Some(self.line(stats, details)?)
            }
            None => None,
        };
        Ok(Some((reading, line)))
    }

    fn read(&self, stats: &Stats) -> Reading {
        let cpu = &stats.cpu_stats;
        let cores = if cpu.online_cpus > 0 {
            cpu.online_cpus
        } else {
            cpu.cpu_usage.percpu_usage.as_ref().map_or(0, |cpus| cpus.len() as u64)
        };
        let memory = &stats.memory_stats;
        // Docker CLI removes reclaimable cache, using different counters on cgroup v1 and v2.
        let cache = memory
            .stats
            .as_ref()
            .and_then(|stats| stats.total_inactive_file.or(stats.inactive_file))
            .filter(|&cache| cache < memory.usage)
            .unwrap_or(0);
        let mut reading = Reading {
            name: stats
                .name
                .as_deref()
                .or_else(|| self.names.first().map(String::as_str))
                .unwrap_or(&self.id)
                .trim_start_matches('/')
                .to_string(),
            cpu_total: cpu.cpu_usage.total_usage,
            cpu_system: cpu.system_cpu_usage,
            cores,
            mem_used: memory.usage - cache,
            mem_limit: memory.limit,
            net_rx: 0,
            net_tx: 0,
            block_read: 0,
            block_write: 0,
        };
        for network in stats.networks.iter().flat_map(|interfaces| interfaces.values()) {
            reading.net_rx = reading.net_rx.saturating_add(network.rx_bytes);
            reading.net_tx = reading.net_tx.saturating_add(network.tx_bytes);
        }
        for device in stats.blkio_stats.io_service_bytes_recursive.iter().flatten() {
            if device.op.eq_ignore_ascii_case("read") {
                reading.block_read = reading.block_read.saturating_add(device.value);
            } else if device.op.eq_ignore_ascii_case("write") {
                reading.block_write = reading.block_write.saturating_add(device.value);
            }
        }
        reading
    }

    fn line(&self, stats: Stats, details: &Details) -> Result<String, String> {
        let Reading {
            name,
            cpu_total,
            cpu_system,
            cores,
            mem_used,
            mem_limit,
            net_rx,
            net_tx,
            block_read,
            block_write,
        } = self.read(&stats);
        let previous = &stats.precpu_stats;
        let cpu_percent = cpu_percent(
            (cpu_total, cpu_system),
            (previous.cpu_usage.total_usage, previous.system_cpu_usage),
            cores,
        );
        let mem_percent = if mem_limit > 0 {
            mem_used as f64 / mem_limit as f64 * 100.0
        } else {
            0.0
        };
        let id = self.id.get(..12).unwrap_or(&self.id);
        let line = StatsLine {
            id,
            container: id,
            name: &name,
            cpu: format!("{cpu_percent:.2}%"),
            memory: format!("{mem_used}B / {mem_limit}B"),
            memory_percent: format!("{mem_percent:.2}%"),
            network: format!("{net_rx}B / {net_tx}B"),
            block: format!("{block_read}B / {block_write}B"),
            pids: stats.pids_stats.current.to_string(),
            details,
        };
        serde_json::to_string(&line).map_err(|e| e.to_string())
    }
}

pub fn decode<T: DeserializeOwned>(status: u16, truncated: bool, body: &[u8]) -> Result<T, String> {
    if status != 200 {
        return Err(format!("Docker HTTP request returned {status}"));
    }
    if truncated {
        return Err("Docker HTTP response exceeded the size limit".into());
    }
    serde_json::from_slice(body).map_err(|e| format!("invalid Docker JSON: {e}"))
}
