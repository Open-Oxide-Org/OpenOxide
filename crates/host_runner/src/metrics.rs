//! Host metrics read straight from `/proc`, `/sys` and `statvfs`. Rates and CPU shares are the
//! change since the previous sample, so the first one reports them as 0.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agent_proto::Status;
use agent_proto::rpc::{CpuBreakdown, ServerMetricPoint, Temperature};

use crate::capabilities::procfs;

pub const STREAM_EVERY: Duration = Duration::from_secs(1);

const SECTOR_BYTES: u64 = 512;
/// Software interfaces whose traffic a physical interface already counts.
const VIRTUAL_INTERFACES: [&str; 9] = [
    "veth", "docker", "br-", "cali", "virbr", "flannel", "cni", "vnet", "bond",
];
/// Block devices that are not disks, or that sit on top of one.
const VIRTUAL_DISKS: [&str; 7] = ["loop", "ram", "zram", "dm-", "md", "sr", "fd"];

/// Cumulative jiffies of one `cpu` line. Guest time is already inside `user` and `nice`.
#[derive(Clone, Copy, Default)]
struct CpuTimes {
    user: u64,
    nice: u64,
    system: u64,
    idle: u64,
    iowait: u64,
    irq: u64,
    softirq: u64,
    steal: u64,
    guest: u64,
    guest_nice: u64,
}

impl CpuTimes {
    fn parse(fields: &str) -> Self {
        let mut values = fields.split_whitespace().map(|v| v.parse().unwrap_or(0));
        let mut next = || values.next().unwrap_or(0);
        Self {
            user: next(),
            nice: next(),
            system: next(),
            idle: next(),
            iowait: next(),
            irq: next(),
            softirq: next(),
            steal: next(),
            guest: next(),
            guest_nice: next(),
        }
    }

    fn total(&self) -> u64 {
        self.user + self.nice + self.system + self.idle + self.iowait + self.irq + self.softirq + self.steal
    }

    fn busy_since(&self, earlier: &Self) -> f64 {
        let total = self.total().saturating_sub(earlier.total());
        let idle = (self.idle + self.iowait).saturating_sub(earlier.idle + earlier.iowait);
        percent(total.saturating_sub(idle), total)
    }

    fn breakdown_since(&self, earlier: &Self) -> CpuBreakdown {
        let total = self.total().saturating_sub(earlier.total());
        let share = |now: u64, before: u64| percent(now.saturating_sub(before), total);
        CpuBreakdown {
            user: share(
                self.user.saturating_sub(self.guest),
                earlier.user.saturating_sub(earlier.guest),
            ),
            system: share(self.system, earlier.system),
            nice: share(
                self.nice.saturating_sub(self.guest_nice),
                earlier.nice.saturating_sub(earlier.guest_nice),
            ),
            iowait: share(self.iowait, earlier.iowait),
            irq: share(self.irq, earlier.irq),
            softirq: share(self.softirq, earlier.softirq),
            steal: share(self.steal, earlier.steal),
            idle: share(self.idle, earlier.idle),
        }
    }
}

#[derive(Clone, Copy)]
struct DiskCounters {
    read: u64,
    written: u64,
    busy_ms: u64,
}

struct Previous {
    at: Instant,
    cpu: CpuTimes,
    cores: Vec<CpuTimes>,
    disks: HashMap<String, DiskCounters>,
    interfaces: HashMap<String, (u64, u64)>,
}

pub struct Sampler {
    root: PathBuf,
    previous: Option<Previous>,
}

impl Sampler {
    /// `root` is `/` on a real host.
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            previous: None,
        }
    }

    pub fn sample(&mut self) -> Result<ServerMetricPoint, Status> {
        let stat = self.read("proc/stat")?;
        let meminfo = self.read("proc/meminfo")?;
        let mut cpu = CpuTimes::default();
        let mut cores = Vec::new();
        for (label, fields) in stat.lines().filter_map(|line| line.split_once(' ')) {
            match label.strip_prefix("cpu") {
                Some("") => cpu = CpuTimes::parse(fields),
                Some(_) => cores.push(CpuTimes::parse(fields)),
                None => {}
            }
        }
        let current = Previous {
            at: Instant::now(),
            cpu,
            cores,
            disks: self.disks(),
            interfaces: self.interfaces(),
        };

        let mut point = ServerMetricPoint {
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
            network_in: current.interfaces.values().map(|(rx, _)| *rx as f64).sum(),
            network_out: current.interfaces.values().map(|(_, tx)| *tx as f64).sum(),
            temperatures: self.temperatures(),
            ..Default::default()
        };
        self.memory(&meminfo, &mut point);

        let load = self.read("proc/loadavg").unwrap_or_default();
        let mut load = load.split_whitespace().map(|v| v.parse().unwrap_or(0.0));
        point.load1 = load.next().unwrap_or(0.0);
        point.load5 = load.next().unwrap_or(0.0);
        point.load15 = load.next().unwrap_or(0.0);
        point.uptime = self
            .read("proc/uptime")
            .ok()
            .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok())
            .map_or(0, |seconds| seconds as u64);

        if let Some(root) = self.root.to_str()
            && let Ok((used, total)) = procfs::disk_usage(root)
        {
            point.disk_used_gb = used as f64 / 1e9;
            point.disk_total_gb = total as f64 / 1e9;
        }

        if let Some(previous) = &self.previous {
            compare(previous, &current, &mut point);
        }
        self.previous = Some(current);
        Ok(point)
    }

    fn read(&self, path: &str) -> Result<String, Status> {
        fs::read_to_string(self.root.join(path)).map_err(|e| Status::unavailable(format!("/{path}: {e}")))
    }

    fn memory(&self, meminfo: &str, point: &mut ServerMetricPoint) {
        let bytes: HashMap<&str, u64> = meminfo
            .lines()
            .filter_map(|line| {
                let (key, rest) = line.split_once(':')?;
                Some((key, rest.split_whitespace().next()?.parse::<u64>().ok()? * 1024))
            })
            .collect();
        let get = |key: &str| bytes.get(key).copied().unwrap_or(0);
        let gb = |bytes: u64| bytes as f64 / 1e9;
        point.mem_total_gb = gb(get("MemTotal"));
        point.mem_used_gb = gb(get("MemTotal").saturating_sub(get("MemAvailable")));
        point.mem_cache_gb = gb(get("Buffers") + get("Cached") + get("SReclaimable"));
        point.swap_total_gb = gb(get("SwapTotal"));
        point.swap_used_gb = gb(get("SwapTotal").saturating_sub(get("SwapFree")));
    }

    /// Whole physical disks only: partitions have no `/sys/block` entry of their own.
    fn disks(&self) -> HashMap<String, DiskCounters> {
        let text = self.read("proc/diskstats").unwrap_or_default();
        text.lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                let name = *fields.get(2)?;
                if VIRTUAL_DISKS.iter().any(|prefix| name.starts_with(prefix))
                    || !self.root.join("sys/block").join(name).exists()
                {
                    return None;
                }
                let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
                let counters = DiskCounters {
                    read: number(5)?.saturating_mul(SECTOR_BYTES),
                    written: number(9)?.saturating_mul(SECTOR_BYTES),
                    busy_ms: number(12)?,
                };
                Some((name.to_string(), counters))
            })
            .collect()
    }

    fn interfaces(&self) -> HashMap<String, (u64, u64)> {
        let text = self.read("proc/net/dev").unwrap_or_default();
        text.lines()
            .skip(2)
            .filter_map(|line| {
                let (name, rest) = line.split_once(':')?;
                let name = name.trim();
                if name == "lo" || VIRTUAL_INTERFACES.iter().any(|prefix| name.starts_with(prefix)) {
                    return None;
                }
                let mut fields = rest.split_whitespace();
                let rx = fields.next()?.parse().ok()?;
                let tx = fields.nth(7)?.parse().ok()?;
                Some((name.to_string(), (rx, tx)))
            })
            .collect()
    }

    fn temperatures(&self) -> Vec<Temperature> {
        let Ok(chips) = fs::read_dir(self.root.join("sys/class/hwmon")) else {
            return Vec::new();
        };
        let text = |path: PathBuf| fs::read_to_string(path).ok().map(|value| value.trim().to_string());
        let mut temperatures = Vec::new();
        for chip in chips.flatten().map(|entry| entry.path()) {
            let chip_name = text(chip.join("name")).unwrap_or_else(|| "sensor".into());
            let Ok(files) = fs::read_dir(&chip) else { continue };
            for file in files.flatten() {
                let file = file.file_name();
                let Some(input) = file
                    .to_str()
                    .and_then(|name| name.strip_suffix("_input"))
                    .filter(|name| name.starts_with("temp"))
                else {
                    continue;
                };
                let Some(celsius) = text(chip.join(format!("{input}_input")))
                    .and_then(|value| value.parse::<f64>().ok())
                    .map(|millidegrees| millidegrees / 1000.0)
                    .filter(|celsius| *celsius > 0.0 && *celsius < 200.0)
                else {
                    continue;
                };
                let label = text(chip.join(format!("{input}_label"))).unwrap_or_else(|| input.to_string());
                temperatures.push(Temperature {
                    sensor: format!("{chip_name} {label}"),
                    celsius,
                });
            }
        }
        temperatures.sort_by(|a, b| a.sensor.cmp(&b.sensor));
        temperatures
    }
}

/// A counter that went back was reset, and contributes nothing.
fn compare(previous: &Previous, current: &Previous, point: &mut ServerMetricPoint) {
    point.cpu = current.cpu.busy_since(&previous.cpu);
    point.cpu_breakdown = Some(current.cpu.breakdown_since(&previous.cpu));
    point.cpu_per_core = current
        .cores
        .iter()
        .zip(&previous.cores)
        .map(|(now, before)| now.busy_since(before))
        .collect();

    let elapsed = current.at.duration_since(previous.at).as_secs_f64();
    if elapsed <= 0.0 {
        return;
    }
    let rate = |now: u64, before: u64| now.saturating_sub(before) as f64 / elapsed;
    for (name, now) in &current.disks {
        let Some(before) = previous.disks.get(name) else {
            continue;
        };
        point.disk_read_rate += rate(now.read, before.read);
        point.disk_write_rate += rate(now.written, before.written);
        // The busiest disk is the one that limits the host.
        let util = (rate(now.busy_ms, before.busy_ms) / 10.0).min(100.0);
        point.disk_util = point.disk_util.max(util);
    }
    for (name, (rx, tx)) in &current.interfaces {
        let Some((rx_before, tx_before)) = previous.interfaces.get(name) else {
            continue;
        };
        point.net_rx_rate += rate(*rx, *rx_before);
        point.net_tx_rate += rate(*tx, *tx_before);
    }
}

fn percent(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (100.0 * part as f64 / total as f64).clamp(0.0, 100.0)
    }
}
