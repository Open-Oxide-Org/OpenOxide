use agent_grpc::AgentServiceClient;
use agent_grpc::client::{Bearer, Client};
use agent_grpc::v1::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const TOKEN: &str = "CANARY-TOK-7f3a";
pub const ADDR: &str = "127.0.0.1:50999";
pub const SOCKET: &str = "/tmp/sock/docker.sock";
pub const DATA: &str = "/var/lib/openoxide";
pub const WORK: &str = "/tmp/work";

/// A client for the daemon's opt-in loopback listener.
pub async fn connect(token: Option<&str>) -> Result<Client, tonic::transport::Error> {
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{ADDR}"))?
        .connect()
        .await?;
    Ok(AgentServiceClient::with_interceptor(channel, Bearer::new(token)))
}

/// Panics unless the sandbox of `scripts/host-chaos.sh` is what surrounds us.
pub fn require() {
    assert_eq!(
        std::env::var("OXIDE_CHAOS").as_deref(),
        Ok("1"),
        "not in the chaos sandbox"
    );
    let interfaces = std::fs::read_to_string("/proc/net/dev").unwrap();
    let names: Vec<_> = interfaces
        .lines()
        .filter_map(|l| l.split_once(':'))
        .map(|p| p.0.trim())
        .collect();
    assert_eq!(names, ["lo"], "network is not private");
    let fake = std::fs::read_to_string("/usr/local/bin/docker").unwrap_or_default();
    assert!(fake.contains("/tmp/work/ps.hang"), "`docker` is not the fake CLI");
}

/// A scenario's own runtime, on the cores the daemon does not use.
pub fn scenario<F: std::future::Future>(body: F) -> F::Output {
    require();
    for directory in ["/tmp/sock", WORK, "/tmp/work/pids"] {
        std::fs::create_dir_all(directory).unwrap();
    }
    let _ = std::fs::remove_file("/tmp/work/ps.hang");
    let _ = std::fs::remove_file("/tmp/work/ps.json");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let out = runtime.block_on(body);
    runtime.shutdown_timeout(Duration::from_millis(200));
    out
}

pub fn note(id: &str, text: impl std::fmt::Display) {
    println!("[{id}] {text}");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/tmp/out/report.jsonl")
    {
        let _ = writeln!(file, "{}", serde_json::json!({"id": id, "note": text.to_string()}));
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Vitals {
    pub rss_kb: u64,
    pub hwm_kb: u64,
    pub threads: u64,
    pub fds: usize,
    pub ticks: u64,
    pub zombies: usize,
}

pub fn vitals(pid: u32) -> Vitals {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let field = |name: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0u64)
    };
    let stat = |pid: &str| std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = |text: &str| {
        text.rsplit_once(") ")
            .map(|p| p.1.split(' ').map(String::from).collect::<Vec<_>>())
    };
    let ticks = after(&stat(&pid.to_string()))
        .map(|f| f[11].parse::<u64>().unwrap_or(0) + f[12].parse::<u64>().unwrap_or(0))
        .unwrap_or(0);
    let zombies = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|name| name.parse::<u32>().is_ok())
        .filter(|name| after(&stat(name)).is_some_and(|f| f[0] == "Z" && f[1] == pid.to_string()))
        .count();
    Vitals {
        rss_kb: field("VmRSS:"),
        hwm_kb: field("VmHWM:"),
        threads: field("Threads:"),
        fds: std::fs::read_dir(format!("/proc/{pid}/fd")).map_or(0, |d| d.count()),
        ticks,
        zombies,
    }
}

#[derive(Default)]
pub struct Options {
    pub env: Vec<(String, String)>,
    /// Arguments of `prlimit`, for example `--nofile=256`.
    pub prlimit: Vec<String>,
    /// Keep the data directory of the previous daemon.
    pub keep_data: bool,
}

pub struct Daemon {
    pub child: Child,
    pub pid: u32,
    log: PathBuf,
    pub base: Vitals,
}

pub fn wipe(directory: &str) {
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        let _ = if path.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
    }
}

impl Daemon {
    pub fn command(options: &Options, log: &Path) -> Command {
        let mut words: Vec<String> = vec!["taskset".into(), "-c".into(), "0,1".into()];
        if !options.prlimit.is_empty() {
            words.push("prlimit".into());
            words.extend(options.prlimit.clone());
        }
        words.push("/tmp/openoxide-host".into());
        let mut cmd = Command::new(&words[0]);
        cmd.args(&words[1..])
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("HOME", "/tmp")
            .env("OPENOXIDE_GRPC_LISTEN", ADDR)
            .env("OPENOXIDE_TOKEN", TOKEN)
            .env("OPENOXIDE_DOCKER_SOCKET", SOCKET)
            .env("OPENOXIDE_ALLOW_SHELL", "1")
            .env("OPENOXIDE_DATA_DIR", DATA)
            .env("OPENOXIDE_FS_ROOTS", WORK)
            .envs(options.env.clone())
            .stdout(Stdio::null())
            .stderr(std::fs::File::options().create(true).append(true).open(log).unwrap());
        cmd
    }

    pub async fn start(options: Options) -> Daemon {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if !options.keep_data {
            wipe(DATA);
        }
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let log = PathBuf::from(format!("/tmp/out/stderr-{}-{n}.log", std::process::id()));
        let child = Self::command(&options, &log).spawn().unwrap();
        let pid = child.id();
        let mut daemon = Daemon {
            child,
            pid,
            log,
            base: Vitals::default(),
        };
        let started = Instant::now();
        loop {
            if let Ok(mut client) = connect(Some(TOKEN)).await
                && client.get_agent_info(AgentInfoRequest::default()).await.is_ok()
            {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "daemon did not start: {}",
                daemon.stderr()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        assert!(status.contains("Cpus_allowed_list:\t0-1"), "daemon is not on two cores");
        tokio::time::sleep(Duration::from_secs(3)).await;
        daemon.base = vitals(pid);
        daemon
    }

    pub async fn client(&self) -> Client {
        connect(Some(TOKEN)).await.expect("connect")
    }

    pub fn vitals(&self) -> Vitals {
        vitals(self.pid)
    }

    pub fn stderr(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    pub fn alive(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// Alive, never panicked, and its memory peak within the gate.
    pub fn healthy(&mut self, id: &str) {
        assert!(
            self.alive(),
            "[{id}] daemon died: {:?} {}",
            self.child.try_wait(),
            self.stderr()
        );
        let log = self.stderr();
        assert!(!log.contains("panicked at"), "[{id}] daemon panicked: {log}");
        assert!(!log.contains(TOKEN), "[{id}] token in the log");
        let v = self.vitals();
        note(
            id,
            format!(
                "vitals rss={}kB hwm={}kB threads={} fds={} zombies={}",
                v.rss_kb, v.hwm_kb, v.threads, v.fds, v.zombies
            ),
        );
        assert!(v.hwm_kb <= 64 * 1024, "[{id}] peak RSS {} kB over 64 MB", v.hwm_kb);
    }

    /// After the faults are gone, everything goes back to the idle baseline within 30 s.
    pub async fn quiesce(&mut self, id: &str) {
        let started = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let v = self.vitals();
            let settled = v.threads <= self.base.threads.max(4)
                && v.fds <= self.base.fds + 2
                && v.rss_kb <= self.base.rss_kb + 6 * 1024
                && v.zombies == 0;
            if settled {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "[{id}] did not settle: {v:?}, baseline {:?}",
                self.base
            );
        }
        self.healthy(id);
    }

    pub fn terminate(&mut self) -> (Duration, Option<std::process::ExitStatus>) {
        let started = Instant::now();
        unsafe { libc::kill(self.pid as i32, libc::SIGTERM) };
        while started.elapsed() < Duration::from_secs(12) {
            if let Some(status) = self.child.try_wait().unwrap() {
                return (started.elapsed(), Some(status));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (started.elapsed(), None)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `GetAgentInfo` every 100 ms: it needs no I/O, so a delay means the async thread is blocked.
pub struct Probe {
    samples: Arc<Mutex<Vec<Duration>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Probe {
    pub async fn start(daemon: &Daemon) -> Probe {
        let mut client = daemon.client().await;
        let samples = Arc::new(Mutex::new(Vec::new()));
        let out = samples.clone();
        let task = tokio::spawn(async move {
            loop {
                let started = Instant::now();
                let answered = tokio::time::timeout(
                    Duration::from_secs(5),
                    client.get_agent_info(AgentInfoRequest::default()),
                )
                .await;
                let took = if matches!(answered, Ok(Ok(_))) {
                    started.elapsed()
                } else {
                    Duration::from_secs(5)
                };
                out.lock().unwrap().push(took);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        Probe { samples, task }
    }

    pub fn finish(self, id: &str) {
        assert!(self.report(id), "[{id}] latency gate");
    }

    /// Records the latencies and says whether they met the gate.
    pub fn report(self, id: &str) -> bool {
        self.task.abort();
        let mut s = self.samples.lock().unwrap().clone();
        s.sort();
        if s.is_empty() {
            return true;
        }
        let at = |p: f64| s[((s.len() - 1) as f64 * p) as usize];
        let (p95, p99, max) = (at(0.95), at(0.99), at(1.0));
        note(id, format!("probe n={} p95={p95:?} p99={p99:?} max={max:?}", s.len()));
        p95 <= Duration::from_millis(25) && p99 <= Duration::from_millis(100) && max <= Duration::from_millis(500)
    }
}

pub fn exec(command: &str, timeout_seconds: u32) -> ExecTaskRequest {
    ExecTaskRequest {
        command: command.into(),
        timeout_seconds,
        ..Default::default()
    }
}

/// Runs a command to its final frame: `(stdout, stderr, exit code, error)`.
pub async fn run(
    client: &mut Client,
    request: ExecTaskRequest,
) -> Result<(Vec<u8>, Vec<u8>, i32, String), tonic::Status> {
    let mut stream = client.exec_task(request).await?.into_inner();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    while let Some(frame) = stream.message().await? {
        match frame.kind() {
            ExecTaskOutputKind::ExecTaskOutputStdout => out.extend(frame.data),
            ExecTaskOutputKind::ExecTaskOutputStderr => err.extend(frame.data),
            _ => return Ok((out, err, frame.exit_code, frame.error)),
        }
    }
    Ok((out, err, -2, "stream ended without a final frame".into()))
}

pub async fn history(client: &mut Client) -> Result<GetMetricsHistoryResponse, tonic::Status> {
    client
        .get_metrics_history(GetMetricsHistoryRequest {
            range: MetricsRange::Hour.into(),
            include_containers: true,
            include_databases: true,
        })
        .await
        .map(tonic::Response::into_inner)
}

pub fn has_history(info: &AgentInfoResponse) -> bool {
    info.capabilities.iter().any(|c| c == "metrics_history")
}

pub async fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while !done() {
        if started.elapsed() > limit {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    true
}

pub fn process_exists(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| !s.rsplit_once(") ").is_some_and(|p| p.1.starts_with('Z')))
}
