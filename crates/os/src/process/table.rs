//! A live process table read from the host's `/proc`, and the signals that stop one. Nothing here keeps history: CPU shares come from two readings the caller holds.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::system::usage::{CpuTimes, parse_cpu_times, parse_meminfo, parse_proc_uptime};

/// The most processes one table carries.
pub const PROCESS_LIMIT: usize = 1000;
/// The most characters of a command line one entry carries.
pub const COMMAND_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessState {
    Running,
    Sleeping,
    /// Uninterruptible, usually waiting on disk; signals wait until it returns.
    DiskSleep,
    Stopped,
    Zombie,
    Idle,
    #[serde(other)]
    Unknown,
}

impl ProcessState {
    pub fn from_code(code: char) -> Self {
        match code {
            'R' => Self::Running,
            'S' => Self::Sleeping,
            'D' => Self::DiskSleep,
            'T' | 't' => Self::Stopped,
            'Z' | 'X' => Self::Zombie,
            'I' => Self::Idle,
            _ => Self::Unknown,
        }
    }
}

/// Where a process runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessScope {
    Host,
    /// Inside a container.
    Docker,
    Kernel,
}

/// Why signalling a process is dangerous. Only [`Protection::blocks`] ones are refused; the rest are warnings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    Init,
    Agent,
    Docker,
    Containerd,
    Systemd,
    Ssh,
    Kernel,
}

impl Protection {
    pub fn of(pid: u32, name: &str, scope: ProcessScope) -> Option<Self> {
        if pid <= 1 {
            return Some(Self::Init);
        }
        if scope == ProcessScope::Kernel {
            return Some(Self::Kernel);
        }
        // The kernel cuts `comm` to 15 characters.
        match name {
            "openoxide-host" => Some(Self::Agent),
            "dockerd" => Some(Self::Docker),
            "sshd" | "sshd-session" | "sshd-auth" => Some(Self::Ssh),
            _ if name.starts_with("containerd") => Some(Self::Containerd),
            _ if name == "systemd" || name.starts_with("systemd-") => Some(Self::Systemd),
            _ => None,
        }
    }

    /// Whether the signal is refused outright: init and kernel threads cannot be stopped this way.
    pub fn blocks(self) -> bool {
        matches!(self, Self::Init | Self::Kernel)
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Init => "the init process",
            Self::Agent => "the OpenOxide agent",
            Self::Docker => "the Docker daemon",
            Self::Containerd => "the container runtime",
            Self::Systemd => "part of systemd",
            Self::Ssh => "the SSH server",
            Self::Kernel => "a kernel thread",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessSignal {
    Term,
    Kill,
}

impl ProcessSignal {
    /// The name `kill` takes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Term => "TERM",
            Self::Kill => "KILL",
        }
    }

    fn number(self) -> i32 {
        match self {
            Self::Term => libc::SIGTERM,
            Self::Kill => libc::SIGKILL,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProcessEntry {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub command: String,
    pub user: String,
    pub state: ProcessState,
    /// Percent of one core, as `top` counts it.
    pub cpu_percent: f64,
    pub rss_bytes: u64,
    pub threads: u32,
    pub uptime_seconds: u64,
    /// Start time in ticks since boot, which tells a reused pid from the listed one.
    pub start_id: u64,
    pub scope: ProcessScope,
    pub protection: Option<Protection>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcessTable {
    /// Busy share of the whole host, 0 to 100.
    pub cpu_percent: f64,
    pub cores: u32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub load1: f64,
    pub load5: f64,
    pub load15: f64,
    /// Every process on the host, including those the cap left out.
    pub total: u32,
    pub processes: Vec<ProcessEntry>,
    /// No earlier reading was recent enough, so every CPU share is still zero.
    #[serde(default)]
    pub cpu_pending: bool,
}

/// The process the caller means to signal, as it was listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalTarget {
    pub pid: u32,
    pub name: String,
    pub start_id: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum SignalError {
    #[error("Process {0} is {reason} and cannot be signalled.", reason = .1.reason())]
    Protected(u32, Protection),
    #[error("Process {0} has already exited.")]
    Gone(u32),
    #[error("Process {0} is now a different program; refresh and try again.")]
    Changed(u32),
    #[error("Could not signal the process: {0}")]
    Failed(io::Error),
}

impl SignalTarget {
    /// Refuses the signal unless `found`, read just now, is still this process and can be signalled.
    pub fn check(&self, name: &str, start_id: u64, scope: ProcessScope) -> Result<(), SignalError> {
        if let Some(protection) = Protection::of(self.pid, name, scope).filter(|protection| protection.blocks()) {
            return Err(SignalError::Protected(self.pid, protection));
        }
        if name != self.name || start_id != self.start_id {
            return Err(SignalError::Changed(self.pid));
        }
        Ok(())
    }
}

/// Keeps the heaviest processes by CPU and by memory, so either sort still shows its leaders.
pub fn cap_processes(processes: &mut Vec<ProcessEntry>, limit: usize) {
    if processes.len() <= limit {
        return;
    }
    let mut by_cpu: Vec<usize> = (0..processes.len()).collect();
    let mut by_memory = by_cpu.clone();
    by_cpu.sort_by(|&a, &b| processes[b].cpu_percent.total_cmp(&processes[a].cpu_percent));
    by_memory.sort_by_key(|&index| std::cmp::Reverse(processes[index].rss_bytes));
    let mut kept = HashSet::with_capacity(limit);
    for index in by_cpu
        .into_iter()
        .zip(by_memory)
        .flat_map(|(cpu, memory)| [cpu, memory])
    {
        if kept.len() == limit {
            break;
        }
        kept.insert(index);
    }
    let mut index = 0;
    processes.retain(|_| {
        index += 1;
        kept.contains(&(index - 1))
    });
}

fn shortened(command: &str) -> String {
    command.chars().take(COMMAND_LIMIT).collect()
}

/// The fields of `/proc/<pid>/stat` the table needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PidStat {
    pub name: String,
    pub state: ProcessState,
    pub ppid: u32,
    /// User and system time, in clock ticks.
    pub ticks: u64,
    pub threads: u32,
    pub start_ticks: u64,
    pub kernel_thread: bool,
}

pub fn parse_pid_stat(stat: &str) -> Option<PidStat> {
    const KTHREAD_FLAG: u64 = 0x0020_0000;
    // The name may itself hold spaces and parentheses, so it ends at the last one.
    let (head, tail) = stat.rsplit_once(')')?;
    let (_, name) = head.split_once('(')?;
    let fields: Vec<&str> = tail.split_whitespace().collect();
    let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
    Some(PidStat {
        name: name.to_string(),
        state: ProcessState::from_code(fields.first()?.chars().next()?),
        ppid: u32::try_from(number(1)?).ok()?,
        kernel_thread: number(6)? & KTHREAD_FLAG != 0,
        ticks: number(11)?.saturating_add(number(12)?),
        threads: u32::try_from(number(17)?).ok()?,
        start_ticks: number(19)?,
    })
}

/// The real uid and resident bytes from `/proc/<pid>/status`; kernel threads have no memory.
pub fn parse_pid_status(status: &str) -> (Option<u32>, u64) {
    let field = |key: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|value| value.parse::<u64>().ok())
    };
    let uid = field("Uid:").and_then(|uid| u32::try_from(uid).ok());
    (uid, field("VmRSS:").unwrap_or(0).saturating_mul(1024))
}

pub fn parse_passwd(passwd: &str) -> HashMap<u32, String> {
    passwd
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let uid = fields.nth(1)?.parse().ok()?;
            Some((uid, name.to_string()))
        })
        .collect()
}

/// Whether a `/proc/<pid>/cgroup` names a container.
pub fn in_container(cgroup: &str) -> bool {
    ["/docker/", "/docker-", "cri-containerd-", "/kubepods", "/libpod-"]
        .iter()
        .any(|marker| cgroup.contains(marker))
}

/// The 1, 5 and 15 minute load averages.
pub fn parse_load_averages(loadavg: &str) -> Option<[f64; 3]> {
    let mut fields = loadavg.split_whitespace().map(|field| field.parse().ok());
    Some([fields.next()??, fields.next()??, fields.next()??])
}

pub fn count_cores(stat: &str) -> u32 {
    let cores = stat
        .lines()
        .filter(|line| {
            line.strip_prefix("cpu")
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        })
        .count();
    u32::try_from(cores).unwrap_or(u32::MAX).max(1)
}

/// One process as read, before its CPU share is known.
#[derive(Clone, Debug)]
pub struct RawProcess {
    pub pid: u32,
    pub stat: PidStat,
    pub command: String,
    pub user: String,
    pub rss_bytes: u64,
    pub scope: ProcessScope,
}

/// One reading of the host.
#[derive(Clone, Debug)]
pub struct ProcSample {
    pub cpu: CpuTimes,
    pub cores: u32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub load: [f64; 3],
    pub uptime_seconds: u64,
    pub ticks_per_second: u64,
    pub processes: Vec<RawProcess>,
}

impl ProcSample {
    /// The table as of this reading, with CPU shares measured since `earlier`.
    pub fn table(&self, earlier: &ProcSample) -> ProcessTable {
        let before: HashMap<u32, &PidStat> = earlier.processes.iter().map(|p| (p.pid, &p.stat)).collect();
        // Jiffies of all cores together, so one core's worth is this divided by the core count.
        let elapsed = self.cpu.total.saturating_sub(earlier.cpu.total);
        let mut processes: Vec<ProcessEntry> = self
            .processes
            .iter()
            .map(|process| {
                let used = before
                    .get(&process.pid)
                    .filter(|stat| stat.start_ticks == process.stat.start_ticks)
                    .map_or(0, |stat| process.stat.ticks.saturating_sub(stat.ticks));
                let cpu_percent = match elapsed {
                    0 => 0.0,
                    elapsed => used as f64 * f64::from(self.cores) * 100.0 / elapsed as f64,
                };
                let started = process.stat.start_ticks / self.ticks_per_second.max(1);
                ProcessEntry {
                    pid: process.pid,
                    ppid: process.stat.ppid,
                    name: process.stat.name.clone(),
                    command: shortened(&process.command),
                    user: process.user.clone(),
                    state: process.stat.state,
                    cpu_percent,
                    rss_bytes: process.rss_bytes,
                    threads: process.stat.threads,
                    uptime_seconds: self.uptime_seconds.saturating_sub(started),
                    start_id: process.stat.start_ticks,
                    scope: process.scope,
                    protection: Protection::of(process.pid, &process.stat.name, process.scope),
                }
            })
            .collect();
        let total = u32::try_from(processes.len()).unwrap_or(u32::MAX);
        cap_processes(&mut processes, PROCESS_LIMIT);
        ProcessTable {
            cpu_percent: self.cpu.percent_since(&earlier.cpu).unwrap_or(0.0),
            cores: self.cores,
            mem_used: self.mem_used,
            mem_total: self.mem_total,
            load1: self.load[0],
            load5: self.load[1],
            load15: self.load[2],
            total,
            processes,
            cpu_pending: false,
        }
    }
}

/// The host's own `/proc`; tests point it at a fixture.
#[derive(Clone, Debug)]
pub struct ProcFs {
    pub proc: PathBuf,
    pub passwd: PathBuf,
}

impl Default for ProcFs {
    fn default() -> Self {
        Self {
            proc: "/proc".into(),
            passwd: "/etc/passwd".into(),
        }
    }
}

impl ProcFs {
    fn text(&self, path: &str) -> io::Result<String> {
        std::fs::read(self.proc.join(path)).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    fn scope(&self, pid: u32, stat: &PidStat) -> ProcessScope {
        if stat.kernel_thread {
            ProcessScope::Kernel
        } else if self
            .text(&format!("{pid}/cgroup"))
            .is_ok_and(|group| in_container(&group))
        {
            ProcessScope::Docker
        } else {
            ProcessScope::Host
        }
    }

    /// `None` when the process exited while being read.
    fn process(&self, pid: u32, users: &HashMap<u32, String>) -> Option<RawProcess> {
        let stat = parse_pid_stat(&self.text(&format!("{pid}/stat")).ok()?)?;
        let (uid, rss_bytes) = parse_pid_status(&self.text(&format!("{pid}/status")).ok()?);
        let line = self.text(&format!("{pid}/cmdline")).unwrap_or_default();
        let command = shortened(&line.replace('\0', " ")).trim().to_string();
        let user = uid.map_or_else(String::new, |uid| {
            users.get(&uid).cloned().unwrap_or_else(|| uid.to_string())
        });
        Some(RawProcess {
            pid,
            scope: self.scope(pid, &stat),
            command: if command.is_empty() {
                format!("[{}]", stat.name)
            } else {
                command
            },
            user,
            rss_bytes,
            stat,
        })
    }

    pub fn sample(&self) -> io::Result<ProcSample> {
        let unreadable = |file: &str| io::Error::new(io::ErrorKind::InvalidData, format!("unreadable /proc/{file}"));
        let stat = self.text("stat")?;
        let mem = parse_meminfo(&self.text("meminfo")?).ok_or_else(|| unreadable("meminfo"))?;
        let users = std::fs::read_to_string(&self.passwd)
            .map(|passwd| parse_passwd(&passwd))
            .unwrap_or_default();
        let processes = std::fs::read_dir(&self.proc)?
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
            .filter_map(|pid| self.process(pid, &users))
            .collect();
        // SAFETY: `sysconf` only reads a configuration value.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        Ok(ProcSample {
            cpu: parse_cpu_times(&stat).ok_or_else(|| unreadable("stat"))?,
            cores: count_cores(&stat),
            mem_used: mem.used(),
            mem_total: mem.total,
            load: parse_load_averages(&self.text("loadavg")?).ok_or_else(|| unreadable("loadavg"))?,
            uptime_seconds: parse_proc_uptime(&self.text("uptime")?).ok_or_else(|| unreadable("uptime"))?,
            ticks_per_second: u64::try_from(ticks).unwrap_or(100),
            processes,
        })
    }

    /// Refuses `target` unless it can be signalled and is still the listed process. Sends nothing.
    pub fn verify(&self, target: &SignalTarget) -> Result<(), SignalError> {
        if target.pid <= 1 {
            return Err(SignalError::Protected(target.pid, Protection::Init));
        }
        let stat = self
            .text(&format!("{}/stat", target.pid))
            .ok()
            .and_then(|stat| parse_pid_stat(&stat))
            .ok_or(SignalError::Gone(target.pid))?;
        target.check(&stat.name, stat.start_ticks, self.scope(target.pid, &stat))
    }

    /// Signals `target` if [`ProcFs::verify`] allows it.
    pub fn signal(&self, target: &SignalTarget, signal: ProcessSignal) -> Result<(), SignalError> {
        self.verify(target)?;
        // A negative pid would signal a whole process group.
        let pid = libc::pid_t::try_from(target.pid).map_err(|_| SignalError::Gone(target.pid))?;
        // SAFETY: `kill` takes two integers; `pid` is above 1.
        if unsafe { libc::kill(pid, signal.number()) } == 0 {
            return Ok(());
        }
        match io::Error::last_os_error() {
            error if error.raw_os_error() == Some(libc::ESRCH) => Err(SignalError::Gone(target.pid)),
            error => Err(SignalError::Failed(error)),
        }
    }
}
