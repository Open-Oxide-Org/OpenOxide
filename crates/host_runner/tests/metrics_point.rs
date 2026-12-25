use std::fs;
use std::path::Path;
use std::time::Duration;

use host_runner::metrics::Sampler;
use tempfile::TempDir;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

struct Counters {
    /// user nice system idle iowait irq softirq steal guest guest_nice
    cpu: &'static str,
    sectors: (u64, u64, u64),
    net: (u64, u64),
}

fn counters(root: &Path, c: &Counters) {
    write(
        root,
        "proc/stat",
        &format!("cpu  {0}\ncpu0 {0}\ncpu1 {0}\nintr 1 2\n", c.cpu),
    );
    let (read, written, busy) = c.sectors;
    let disk = |name: &str| format!(" 8 0 {name} 1 0 {read} 0 1 0 {written} 0 0 {busy} 0\n");
    write(
        root,
        "proc/diskstats",
        &[disk("sda"), disk("sda1"), disk("loop0"), disk("dm-0")].concat(),
    );
    let (rx, tx) = c.net;
    let interfaces: String = ["eth0", "lo", "veth12", "docker0", "br-9f", "cali3"]
        .iter()
        .map(|name| format!("{name}: {rx} 0 0 0 0 0 0 0 {tx} 0 0 0 0 0 0 0\n"))
        .collect();
    write(root, "proc/net/dev", &format!("header\nheader\n{interfaces}"));
}

fn host() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "proc/meminfo",
        "MemTotal: 8000000 kB\nMemAvailable: 5000000 kB\nBuffers: 1000 kB\nCached: 2000 kB\nSReclaimable: 500 kB\nSwapTotal: 4000000 kB\nSwapFree: 3000000 kB\n",
    );
    write(root, "proc/loadavg", "1.25 0.75 0.50 1/200 99\n");
    write(root, "proc/uptime", "42.90 80.00\n");
    for disk in ["sda", "loop0", "dm-0"] {
        fs::create_dir_all(root.join("sys/block").join(disk)).unwrap();
    }
    write(root, "sys/class/hwmon/hwmon0/name", "coretemp\n");
    write(root, "sys/class/hwmon/hwmon0/temp1_input", "45500\n");
    write(root, "sys/class/hwmon/hwmon0/temp1_label", "Package id 0\n");
    write(root, "sys/class/hwmon/hwmon0/fan1_input", "1200\n");
    dir
}

const FIRST: Counters = Counters {
    cpu: "1000 0 100 800 100 0 0 0 200 0",
    sectors: (100, 200, 0),
    net: (1000, 2000),
};

#[test]
fn the_first_sample_has_gauges_and_no_rates() {
    let dir = host();
    counters(dir.path(), &FIRST);
    let point = Sampler::new(dir.path()).sample().unwrap();

    assert_eq!(point.cpu, 0.0);
    assert!(point.cpu_breakdown.is_none());
    assert!(point.cpu_per_core.is_empty());
    assert_eq!(
        (point.net_rx_rate, point.disk_read_rate, point.disk_util),
        (0.0, 0.0, 0.0)
    );
    assert_eq!((point.load1, point.load5, point.load15), (1.25, 0.75, 0.5));
    assert_eq!(point.uptime, 42);
    assert!((point.mem_used_gb - 3.072).abs() < 1e-9);
    assert!((point.mem_cache_gb - 0.003584).abs() < 1e-9);
    assert!((point.swap_used_gb - 1.024).abs() < 1e-9);
    assert!(point.disk_total_gb > 0.0);
    assert_eq!(point.temperatures.len(), 1);
    assert_eq!(point.temperatures[0].sensor, "coretemp Package id 0");
    assert_eq!(point.temperatures[0].celsius, 45.5);
}

#[test]
fn virtual_interfaces_are_not_counted_twice() {
    let dir = host();
    counters(dir.path(), &FIRST);
    let point = Sampler::new(dir.path()).sample().unwrap();
    assert_eq!((point.network_in, point.network_out), (1000.0, 2000.0));
}

#[test]
fn cpu_shares_do_not_count_guest_time_twice() {
    let dir = host();
    counters(dir.path(), &FIRST);
    let mut sampler = Sampler::new(dir.path());
    sampler.sample().unwrap();
    // +600 user (of which 200 guest), +100 system, +200 idle, +100 iowait: 1000 jiffies.
    counters(
        dir.path(),
        &Counters {
            cpu: "1600 0 200 1000 200 0 0 0 400 0",
            ..FIRST
        },
    );
    let point = sampler.sample().unwrap();

    assert!((point.cpu - 70.0).abs() < 1e-9, "{}", point.cpu);
    let breakdown = point.cpu_breakdown.unwrap();
    assert!((breakdown.user - 40.0).abs() < 1e-9, "{}", breakdown.user);
    assert!((breakdown.iowait - 10.0).abs() < 1e-9);
    assert_eq!(point.cpu_per_core.len(), 2);
}

#[test]
fn rates_come_from_whole_disks_and_real_interfaces_and_survive_resets() {
    let dir = host();
    counters(dir.path(), &FIRST);
    let mut sampler = Sampler::new(dir.path());
    sampler.sample().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    counters(
        dir.path(),
        &Counters {
            sectors: (300, 200, 50),
            net: (11_000, 0),
            ..FIRST
        },
    );
    let point = sampler.sample().unwrap();

    // Only `sda`: 200 sectors of 512 bytes over at least 100 ms.
    assert!(
        point.disk_read_rate > 0.0 && point.disk_read_rate <= 200.0 * 512.0 / 0.1,
        "{point:?}"
    );
    assert!(point.net_rx_rate > 0.0 && point.net_rx_rate <= 100_000.0, "{point:?}");
    assert_eq!(point.net_tx_rate, 0.0, "a counter that went back reads as 0");
    assert_eq!(point.disk_write_rate, 0.0);
    assert!(point.disk_util > 0.0 && point.disk_util <= 100.0);
}

#[test]
fn an_unreadable_proc_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Sampler::new(dir.path()).sample().is_err());
}
