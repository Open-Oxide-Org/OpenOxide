//! The host's allow-listed capabilities, one method per call a panel makes.

use crate::activity::Activity;
use crate::capabilities::container_info::InfoCache;
use crate::capabilities::exec::{self, ExecRequest, Policy};
use crate::capabilities::{docker, stats_stream};
use crate::db_metrics;
use crate::detached::{Job, Jobs};
use crate::hash::sha256_file;
use crate::metrics;
use crate::metrics_store::MetricsStore;
use crate::op_log::OpLog;
use crate::pty::{Pty, PtyEvent};
use crate::update::{Layout, Supervisor};
use crate::{host_files, host_reads, unit_log};
use agent_proto::api::HostApi;
use agent_proto::message::{Capability, HostHello, StreamKind};
use agent_proto::rpc::*;
use agent_proto::trace::{Outcome, Transport};
use agent_proto::wire::{Inbound, Out};
use agent_proto::{MAX_UPDATE_BYTES, PROTOCOL_VERSION, Status};
use host_tasks::{HostTask, TaskEvent};
use os::docker::handles::containers::{ContainerSocketExecStream, ExecEvent, ExecInput};
use os::exec::{CommandExecutor, LocalExecutor};
use os::process::table::{ProcFs, ProcSample, SignalError};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::{Stream, StreamExt};
use wasm_monitor::docker_stats::{Container, Reading};

#[derive(Clone)]
pub struct HostConfig {
    pub allow_shell: bool,
    pub upload_roots: Vec<PathBuf>,
    pub max_upload_bytes: u64,
    pub instance_id: String,
    /// Where `TailUnitLog` reads.
    pub unit_log_dir: PathBuf,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            allow_shell: false,
            upload_roots: vec!["/opt/openoxide".into(), "/var/lib/openoxide".into()],
            max_upload_bytes: 256 << 20,
            instance_id: format!("{:x}", std::process::id()),
            unit_log_dir: UNIT_LOG_DIR.into(),
        }
    }
}

/// The command ids this host has accepted.
#[derive(Default)]
struct SeenCommands(Mutex<VecDeque<CommandDigest>>);

impl SeenCommands {
    /// Records a command id; `false` if it was already accepted.
    fn first_delivery(&self, id: &str) -> bool {
        let id = digest(id);
        let mut seen = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if seen.contains(&id) {
            return false;
        }
        if seen.len() == REMEMBERED_COMMANDS {
            seen.pop_front();
        }
        seen.push_back(id);
        true
    }

    /// For a command that never started, so that sending it again runs it.
    fn forget(&self, id: &str) {
        let id = digest(id);
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|known| *known != id);
    }
}

pub struct HostService {
    policy: Policy,
    pub config: HostConfig,
    seen_commands: Arc<SeenCommands>,
    containers: Arc<InfoCache>,
    state_listings: Arc<Semaphore>,
    snapshot_listings: Arc<Semaphore>,
    container_count: ContainerCount,
    host_reading: HostReading,
    processes: ProcessSampler,
    metrics: Arc<OnceLock<Arc<MetricsStore>>>,
    jobs: Arc<Jobs>,
    activity: Arc<Activity>,
    updater: Option<Updater>,
}

/// The readings later process tables measure CPU against, oldest first; taken only when a table is
/// asked for.
#[derive(Default)]
struct ProcessSampler(tokio::sync::Mutex<VecDeque<(Instant, ProcSample)>>);

/// Closer readings are too coarse to measure, and older ones average over too long.
const BASELINE_AGE: std::ops::RangeInclusive<Duration> = Duration::from_millis(500)..=Duration::from_secs(10);
/// Long enough for the reply to a signal aimed at the agent to leave first.
const SELF_SIGNAL_DELAY: Duration = Duration::from_millis(500);

async fn sample_processes() -> Result<ProcSample, Status> {
    blocking(|| ProcFs::default().sample())
        .await?
        .map_err(|e| Status::internal(format!("processes: {e}")))
}

struct Updater {
    layout: Layout,
    supervisor: Arc<dyn Supervisor>,
    /// Held while an upload is taken; [`Activity`] covers the swap that follows.
    busy: tokio::sync::Mutex<()>,
}

const REMEMBERED_COMMANDS: usize = 4096;

/// A command id is the caller's to size, so only its digest is kept.
type CommandDigest = [u8; 32];

fn digest(id: &str) -> CommandDigest {
    <sha2::Sha256 as sha2::Digest>::digest(id.as_bytes()).into()
}

impl HostService {
    pub fn new(policy: Policy, config: HostConfig) -> Self {
        Self {
            policy,
            config,
            seen_commands: Arc::default(),
            containers: Arc::default(),
            state_listings: Arc::new(Semaphore::new(PARALLEL_STATE_LISTINGS)),
            snapshot_listings: Arc::new(Semaphore::new(PARALLEL_SNAPSHOT_LISTINGS)),
            container_count: ContainerCount::default(),
            host_reading: HostReading::default(),
            processes: ProcessSampler::default(),
            metrics: Arc::default(),
            jobs: Arc::default(),
            activity: Arc::default(),
            updater: None,
        }
    }

    /// Accepts `ApplyUpdate` for the installation at `layout`.
    pub fn with_updater(mut self, layout: Layout, supervisor: Arc<dyn Supervisor>) -> Self {
        self.updater = Some(Updater {
            layout,
            supervisor,
            busy: tokio::sync::Mutex::new(()),
        });
        self
    }

    /// Called once the panel accepts a link: tells a waiting update that this build works.
    pub(crate) fn linked(&self) {
        if let Some(updater) = &self.updater {
            updater.layout.confirm(build_hash());
        }
    }

    /// Runs `work` on its own thread and streams its output. A detached command keeps running when
    /// the stream drops; otherwise a closed stream cancels it.
    fn run_command(
        &self,
        command_id: String,
        detach: bool,
        work: impl FnOnce(&mut dyn exec::Sink) -> Result<i32, exec::ExecError> + Send + 'static,
    ) -> Result<Out<ExecTaskOutput>, Status> {
        let running = self.activity.start()?;
        if !command_id.is_empty() && !self.seen_commands.first_delivery(&command_id) {
            return Err(Status::already_exists("command was already executed"));
        }
        let job = match detach && !command_id.is_empty() {
            true => Some(
                self.jobs
                    .start(&command_id)
                    .inspect_err(|_| self.seen_commands.forget(&command_id))?,
            ),
            false => None,
        };
        let (seen, jobs, started) = (self.seen_commands.clone(), self.jobs.clone(), command_id.clone());
        let (tx, rx) = mpsc::channel(8);
        let (done, finished) = oneshot::channel();
        let (sink_tx, sink_job) = (tx.clone(), job.clone());
        // A command may run for an hour: on the blocking pool a few would queue every other call.
        std::thread::Builder::new()
            .name("exec".into())
            .spawn(move || {
                let result = match sink_job.clone() {
                    Some(job) => work(&mut JobSink { job, deadline: None }),
                    None => work(&mut FrameSink {
                        tx: sink_tx,
                        deadline: None,
                    }),
                };
                if matches!(result, Err(exec::ExecError::NotStarted(_))) {
                    seen.forget(&started);
                }
                // Before the closing frame, so that whoever saw it may update at once.
                drop(running);
                match sink_job {
                    Some(job) => job.finish(closing_frame(result)),
                    None => drop(done.send(result)),
                }
            })
            .map_err(|e| {
                self.seen_commands.forget(&command_id);
                jobs.forget(&command_id);
                Status::resource_exhausted(format!("exec: {e}"))
            })?;
        if let Some(job) = job {
            return Ok(Box::pin(job.attach(0)));
        }
        tokio::spawn(async move {
            let result = finished
                .await
                .unwrap_or_else(|e| Err(exec::ExecError::Spawn(e.to_string())));
            let _ = tx.send(Ok(closing_frame(result))).await;
        });
        Ok(Box::pin(ReceiverStream::new(rx)))
    }

    /// Serves usage history from `metrics`; without it the panel keeps the history itself.
    pub fn with_metrics(self, metrics: Option<Arc<MetricsStore>>) -> Self {
        if let Some(store) = metrics {
            let _ = self.metrics.set(store);
        }
        self
    }

    /// Like [`with_metrics`](Self::with_metrics), for a store that may only open later.
    pub fn with_history(mut self, history: Arc<OnceLock<Arc<MetricsStore>>>) -> Self {
        self.metrics = history;
        self
    }

    pub(crate) fn policy(&self) -> Policy {
        self.policy.clone()
    }
}

/// An upload's temporary file. Removed on drop: a request that is cancelled, or cut off by a stop,
/// never reaches its error path.
struct Unfinished(Option<PathBuf>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

const COUNT_CONTAINERS_EVERY: Duration = Duration::from_secs(10);

/// One reading at a time, handed to everyone who asked before it finished: many callers then cost
/// one Docker listing or one look at the host, and a hung Docker holds a single blocking thread.
struct Shared<T>(tokio::sync::Mutex<Option<(Instant, T)>>);

impl<T> Default for Shared<T> {
    fn default() -> Self {
        Self(tokio::sync::Mutex::new(None))
    }
}

impl<T: Clone> Shared<T> {
    async fn get(&self, read: impl Future<Output = T>) -> T {
        let asked = Instant::now();
        let mut last = self.0.lock().await;
        if let Some((taken, value)) = &*last
            && *taken >= asked
        {
            return value.clone();
        }
        let value = read.await;
        *last = Some((Instant::now(), value.clone()));
        value
    }
}

type ContainerCount = Arc<Shared<Option<u32>>>;
type HostReading = Shared<Result<(ServerMetricPoint, HostInfo), Status>>;

/// `None` when Docker does not answer.
async fn running_containers(policy: Policy, shared: ContainerCount) -> Option<u32> {
    shared.get(count_containers(policy)).await
}

async fn count_containers(policy: Policy) -> Option<u32> {
    let deadline = Instant::now() + Duration::from_secs(3);
    docker::list(&policy, false, deadline)
        .await
        .ok()
        .map(|(_, containers)| u32::try_from(containers.len()).unwrap_or(u32::MAX))
}

fn run_exec(
    policy: &Policy,
    program: &str,
    args: Vec<String>,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<exec::ExecOutput, Status> {
    let req = ExecRequest {
        program: program.into(),
        args,
        stdin,
        timeout_ms: None,
        stream: false,
        cwd: None,
    };
    exec::run(policy, &req, timeout, 4 << 20).map_err(|e| match e {
        exec::ExecError::Denied(m) => Status::permission_denied(m),
        exec::ExecError::Timeout => Status::deadline_exceeded("timeout"),
        other => Status::unavailable(other.to_string()),
    })
}

/// `docker ps` runs at once; the rest wait their turn without holding a blocking thread.
const PARALLEL_STATE_LISTINGS: usize = 2;

async fn list_states(policy: Policy, limit: Arc<Semaphore>) -> Result<exec::ExecOutput, Status> {
    let permit = limit
        .acquire_owned()
        .await
        .map_err(|e| Status::internal(e.to_string()))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        run_exec(
            &policy,
            "docker",
            ["ps", "-a", "--format", "{{json .}}"].map(String::from).into(),
            None,
            Duration::from_secs(15),
        )
    })
    .await
    .map_err(|e| Status::internal(e.to_string()))?
}

/// Snapshot listings at once. With the state listings and the shared count, a hung Docker leaves
/// each holds a bounded amount of memory however hung Docker is.
const PARALLEL_SNAPSHOT_LISTINGS: usize = 3;

/// Containers read at once, which bounds the sockets and replies held while some of them hang.
const PARALLEL_SAMPLES: usize = 6;

/// Whether any container could be read, and the last reason one could not.
#[derive(Default)]
struct SnapshotHealth {
    answered: bool,
    failure: Option<docker::DockerError>,
}

/// How long apart the two readings of a container without an earlier one are taken.
const FIRST_SAMPLE_WINDOW: Duration = Duration::from_secs(1);

async fn stream_stats_snapshot(
    policy: &Arc<Policy>,
    cache: &Arc<InfoCache>,
    ids: &[String],
    listings: &Semaphore,
    tx: &mpsc::Sender<Result<StatsFrame, Status>>,
) -> Result<(), Status> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let permit = listings.acquire().await.map_err(|e| Status::internal(e.to_string()))?;
    let include_stopped = !ids.is_empty();
    let (socket, mut containers) = tokio::select! {
        () = tx.closed() => return Ok(()),
        listed = docker::list(policy, include_stopped, deadline) => listed.map_err(docker_unavailable)?,
    };
    drop(permit);
    if include_stopped {
        containers.retain(|container| docker::selected(container, ids));
    }

    // Containers seen recently are compared with that reading; the rest are read twice, sharing
    // one wait, rather than letting Docker hold each request open for its own.
    let mut health = SnapshotHealth::default();
    let known = containers
        .into_iter()
        .map(|container| {
            let previous = cache.previous_reading(&container.id);
            (container, previous)
        })
        .collect();
    let unmeasured = sample_containers(cache, &socket, known, deadline, tx, &mut health).await?;
    if !unmeasured.is_empty() {
        tokio::select! {
            () = tx.closed() => return Ok(()),
            () = tokio::time::sleep(FIRST_SAMPLE_WINDOW) => {}
        }
        sample_containers(cache, &socket, unmeasured, deadline, tx, &mut health).await?;
    }
    // Some failures only cost their own containers; nothing but failures means Docker is unwell,
    // which an empty snapshot would hide.
    match health.failure {
        Some(error) if !health.answered => Err(docker_unavailable(error)),
        _ => Ok(()),
    }
}

/// Sends a line for each container that has an earlier reading, and returns the others with the
/// reading just taken.
async fn sample_containers(
    cache: &Arc<InfoCache>,
    socket: &str,
    containers: Vec<(Container, Option<Reading>)>,
    deadline: Instant,
    tx: &mpsc::Sender<Result<StatsFrame, Status>>,
    health: &mut SnapshotHealth,
) -> Result<Vec<(Container, Option<Reading>)>, Status> {
    let mut containers = containers.into_iter();
    let mut pending = tokio::task::JoinSet::new();
    let mut unmeasured = Vec::new();
    loop {
        while pending.len() < PARALLEL_SAMPLES && !tx.is_closed() {
            let Some((container, previous)) = containers.next() else {
                break;
            };
            let (cache, socket) = (cache.clone(), socket.to_string());
            pending.spawn(async move {
                let details = cache.details(&socket, &container, deadline).await;
                let sampled = docker::reading_line(&socket, &container, &details, previous.as_ref(), deadline).await?;
                Ok::<_, docker::DockerError>(sampled.map(|(reading, line)| {
                    cache.remember_reading(&container.id, reading.clone());
                    (container, reading, line)
                }))
            });
        }
        // Dropping `pending` aborts the reads of a caller that went away.
        let joined = tokio::select! {
            () = tx.closed() => return Ok(Vec::new()),
            joined = pending.join_next() => joined,
        };
        let Some(result) = joined else {
            return Ok(unmeasured);
        };
        let sampled = match result.map_err(|e| Status::internal(e.to_string()))? {
            Ok(sampled) => sampled,
            Err(error) => {
                tracing::debug!(%error, "left a container out of the stats snapshot");
                health.failure = Some(error);
                continue;
            }
        };
        health.answered = true;
        match sampled {
            Some((_, _, Some(line))) => {
                let frame = StatsFrame {
                    json_line: format!("{line}\n"),
                };
                if tx.send(Ok(frame)).await.is_err() {
                    return Ok(Vec::new());
                }
            }
            Some((container, reading, None)) => unmeasured.push((container, Some(reading))),
            None => {}
        }
    }
}

fn docker_unavailable(error: docker::DockerError) -> Status {
    Status::unavailable(error.to_string())
}

fn parse_states(stdout: &[u8]) -> ContainerStatesResponse {
    let containers = String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .map(|v| {
            let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            ContainerStatePoint {
                container_id: s("ID"),
                name: s("Names"),
                state: s("State"),
                status: s("Status"),
            }
        })
        .collect();
    ContainerStatesResponse { containers }
}

fn safe_destination(roots: &[PathBuf], dest: &str) -> Option<PathBuf> {
    let p = Path::new(dest);
    let clean = p.is_absolute() && !p.components().any(|c| matches!(c, std::path::Component::ParentDir));
    if !clean || !roots.iter().any(|r| p.starts_with(r)) {
        return None;
    }
    // Before any folder is made: a symlink on the way must not lead out of the roots. The last
    // name is not followed, as the rename replaces it.
    let parent = host_files::resolve(p.parent()?).ok()?;
    let inside = roots
        .iter()
        .filter_map(|root| host_files::resolve(root).ok())
        .any(|root| parent.starts_with(root));
    inside.then(|| p.to_path_buf())
}

fn is_protected_destination(policy: &Policy, dest: &Path) -> bool {
    let real = dest
        .parent()
        .and_then(|parent| host_files::resolve(parent).ok())
        .zip(dest.file_name())
        .map(|(parent, name)| parent.join(name));
    real.is_none_or(|real| exec::is_protected(policy, &real, false))
}

/// `<crate version>+<first 12 hex of this binary's SHA-256>`: the panel matches the hash against the
/// release it published, so no hand-bumped or script-supplied label can drift from the running build.
pub fn build_version() -> &'static str {
    static VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let version = env!("CARGO_PKG_VERSION");
        match build_hash() {
            "" => version.to_string(),
            sha256 => format!("{version}+{}", &sha256[..12]),
        }
    });
    &VERSION
}

/// SHA-256 of the running binary; empty when it cannot be read.
fn build_hash() -> &'static str {
    static HASH: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| sha256_file(Path::new("/proc/self/exe")).unwrap_or_default());
    &HASH
}

/// Two counter readings a moment apart, plus what the machine is. Each reads `/proc`, sensors and
/// the disk on a blocking thread; the wait in between holds none, as Docker calls share them.
async fn read_host() -> Result<(ServerMetricPoint, HostInfo), Status> {
    let sampler = blocking(|| {
        let mut sampler = metrics::Sampler::new(Path::new("/"));
        sampler.sample().map(|_| sampler)
    })
    .await??;
    tokio::time::sleep(Duration::from_millis(250)).await;
    blocking(move || describe_host(sampler)).await?
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Status> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Status::internal(e.to_string()))
}

fn describe_host(mut sampler: metrics::Sampler) -> Result<(ServerMetricPoint, HostInfo), Status> {
    let point = sampler.sample()?;
    let host = HostInfo {
        cpu_model: std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|t| {
                t.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split_once(':'))
                    .map(|(_, v)| v.trim().to_string())
            })
            .unwrap_or_default(),
        cpu_cores: std::thread::available_parallelism()
            .map(|n| n.get() as i32)
            .unwrap_or(1),
        os: std::env::consts::OS.into(),
        kernel: std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .unwrap_or_default()
            .trim()
            .into(),
        arch: std::env::consts::ARCH.into(),
    };
    Ok((point, host))
}

impl HostService {
    /// What this host tells the panel when it links.
    pub fn hello(&self) -> HostHello {
        let history = self.metrics.get().is_some();
        let capabilities = [
            Capability::Exec,
            Capability::ReadProc,
            Capability::DiskUsage,
            Capability::Pty,
            Capability::EmitEvent,
            Capability::Log,
            Capability::DetachedExec,
        ]
        .into_iter()
        .chain(history.then_some(Capability::MetricsHistory))
        .chain(history.then_some(Capability::DbMetrics))
        .chain(self.updater.is_some().then_some(Capability::ApplyUpdate))
        .chain(self.config.allow_shell.then_some(Capability::Script))
        .collect();
        HostHello {
            protocol: PROTOCOL_VERSION,
            agent_version: build_version().into(),
            instance_id: self.config.instance_id.clone(),
            arch: std::env::consts::ARCH.into(),
            capabilities,
        }
    }
}

/// Every call a panel makes.
impl HostApi for HostService {
    async fn get_server_metrics(&self) -> Result<ServerMetricsResponse, Status> {
        let (mut point, host) = self.host_reading.get(read_host()).await?;
        point.containers_running = running_containers(self.policy(), self.container_count.clone()).await;
        Ok(ServerMetricsResponse {
            host: Some(host),
            metrics: vec![point],
        })
    }

    async fn get_metrics_history(
        &self,
        request: GetMetricsHistoryRequest,
    ) -> Result<GetMetricsHistoryResponse, Status> {
        let store = self
            .metrics
            .get()
            .cloned()
            .ok_or_else(|| Status::unimplemented("this host keeps no metrics history"))?;
        let range = match request.range {
            MetricsRange::Unspecified => return Err(Status::invalid_argument("unknown metrics range")),
            range => range,
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() as i64);
        tokio::task::spawn_blocking(move || {
            let mut history = store.history(range, request.include_containers, now)?;
            history.databases_supported = true;
            if request.include_databases {
                history.database_series = store.database_history(range, now)?;
            }
            Ok::<_, rusqlite::Error>(history)
        })
        .await
        .map_err(|e| Status::internal(e.to_string()))?
        .map_err(|e| Status::internal(format!("metrics history: {e}")))
    }

    async fn db_insights(&self, request: DbInsightsRequest) -> Result<DbInsightsResponse, Status> {
        let view = match request.view {
            DbInsightsView::Unspecified => return Err(Status::invalid_argument("unknown view")),
            view => view,
        };
        let policy = self.policy();
        let deadline = Instant::now() + Duration::from_secs(5);
        let (socket, containers) = docker::list(&policy, false, deadline)
            .await
            .map_err(docker_unavailable)?;
        let named: Vec<_> = containers
            .into_iter()
            .filter(|container| docker::selected(container, std::slice::from_ref(&request.container)))
            .collect();
        // Only an exact name: an id prefix could pick another container.
        let database = db_metrics::discovery::discover(&socket, &named, deadline)
            .await
            .into_iter()
            .find(|database| database.name == request.container)
            .ok_or_else(|| Status::not_found("no such database container is running on this host"))?;
        Ok(db_metrics::insights::insights(&database, view).await)
    }

    async fn get_container_states(&self) -> Result<ContainerStatesResponse, Status> {
        let out = list_states(self.policy(), self.state_listings.clone()).await?;
        Ok(parse_states(&out.stdout))
    }

    async fn cancel_exec(&self, request: CancelExecRequest) -> Result<(), Status> {
        if let Some(job) = self.jobs.get(&request.command_id) {
            job.cancel();
        }
        Ok(())
    }

    /// Never waits: with no usable earlier reading the CPU shares are marked pending.
    async fn list_processes(&self) -> Result<ProcessTable, Status> {
        let mut readings = self.processes.0.lock().await;
        let now = sample_processes().await?;
        let earlier = readings
            .iter()
            .rev()
            .find(|(at, _)| BASELINE_AGE.contains(&at.elapsed()));
        let mut table = now.table(earlier.map_or(&now, |(_, sample)| sample));
        table.cpu_pending = earlier.is_none();
        // Spaced apart, so that a second viewer does not push out the only reading old enough.
        if readings
            .back()
            .is_none_or(|(at, _)| at.elapsed() >= *BASELINE_AGE.start())
        {
            readings.push_back((Instant::now(), now));
            if readings.len() > 2 {
                readings.pop_front();
            }
        }
        Ok(table)
    }

    async fn signal_process(&self, request: SignalProcessRequest) -> Result<(), Status> {
        let refused = |error: SignalError| match error {
            SignalError::Protected(..) => Status::permission_denied(error.to_string()),
            SignalError::Gone(_) => Status::not_found(error.to_string()),
            SignalError::Changed(_) => Status::failed_precondition(error.to_string()),
            SignalError::Failed(_) => Status::internal(error.to_string()),
        };
        let SignalProcessRequest { target, signal } = request;
        // Stopping the agent itself would cut off its own reply, so that one signal follows it.
        if target.pid == std::process::id() {
            blocking(move || ProcFs::default().verify(&target).map(|()| target))
                .await?
                .map_err(refused)
                .map(|target| {
                    tokio::spawn(async move {
                        tokio::time::sleep(SELF_SIGNAL_DELAY).await;
                        if let Err(error) = ProcFs::default().signal(&target, signal) {
                            tracing::warn!(%error, "could not signal the agent");
                        }
                    });
                })
        } else {
            blocking(move || ProcFs::default().signal(&target, signal))
                .await?
                .map_err(refused)
        }
    }

    async fn db_studio(&self, request: DbStudioRequest) -> Result<DbStudioResponse, Status> {
        crate::db_studio::wire::serve(request).await
    }

    async fn search_packages(&self, request: SearchPackagesRequest) -> Result<PackageMatchList, Status> {
        host_reads::search_packages(request).await
    }

    async fn read_journal(&self, query: JournalQuery) -> Result<JournalPage, Status> {
        host_reads::read_journal(query).await
    }

    async fn list_journal_units(&self) -> Result<JournalUnitList, Status> {
        host_reads::list_journal_units().await
    }

    async fn read_docker(&self, request: ReadDockerRequest) -> Result<Inventory, Status> {
        host_reads::read_docker(request).await
    }

    async fn read_firewall(&self) -> Result<FirewallReading, Status> {
        host_reads::read_firewall().await
    }

    async fn list_units(&self, request: ListUnitsRequest) -> Result<UnitInventory, Status> {
        host_reads::list_units(request).await
    }

    async fn lookup_unit(&self, request: LookupUnitRequest) -> Result<UnitDetails, Status> {
        host_reads::lookup_unit(request).await
    }

    async fn read_unit(&self, request: ReadUnitRequest) -> Result<UnitText, Status> {
        host_reads::read_unit(request).await
    }

    async fn act_on_unit(&self, request: ActOnUnitRequest) -> Result<(), Status> {
        host_reads::act_on_unit(request).await
    }

    async fn list_mounts(&self) -> Result<MountList, Status> {
        host_reads::list_mounts().await
    }

    async fn scan_folder(&self, request: ScanFolderRequest) -> Result<FolderUsage, Status> {
        host_reads::scan_folder(request).await
    }

    async fn list_listening_sockets(&self) -> Result<ListeningSocketList, Status> {
        host_reads::list_listening_sockets().await
    }

    async fn read_host_files(&self, request: ReadHostFilesRequest) -> Result<HostFilesContent, Status> {
        host_files::read_host_files(self.policy(), request).await
    }

    async fn apply_host_files(&self, request: ApplyHostFilesRequest) -> Result<HostFileChanges, Status> {
        host_files::apply_host_files(self.policy(), request).await
    }

    async fn list_host_tree(&self, request: ListHostTreeRequest) -> Result<HostTree, Status> {
        host_files::list_host_tree(self.policy(), request).await
    }

    async fn stream_server_metrics(&self) -> Result<Out<ServerMetricPoint>, Status> {
        let (policy, shared) = (self.policy(), self.container_count.clone());
        let (tx, rx) = mpsc::channel(2);
        tokio::spawn(async move {
            // The sampler holds the previous counters, so a tick is one read instead of two 250 ms apart.
            let mut sampler = metrics::Sampler::new(Path::new("/"));
            let mut tick = tokio::time::interval(metrics::STREAM_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut primed = false;
            let (mut running, mut counted) = (None, None::<Instant>);
            // Listing runs beside the ticks, so a slow Docker leaves the count stale, not the stream.
            let mut counting = None::<JoinHandle<Option<u32>>>;
            loop {
                tick.tick().await;
                if let Some(done) = counting.take_if(|counting| counting.is_finished()) {
                    running = done.await.unwrap_or_default();
                }
                if counting.is_none() && counted.is_none_or(|at| at.elapsed() >= COUNT_CONTAINERS_EVERY) {
                    counted = Some(Instant::now());
                    counting = Some(tokio::spawn(running_containers(policy.clone(), shared.clone())));
                }
                // A few `/proc` reads: not worth queueing behind Docker calls in the blocking pool.
                let item = sampler.sample().map(|mut point| {
                    point.containers_running = running;
                    point
                });
                // The first reading only primes the counters: it has no CPU figure to report.
                if item.is_ok() && !std::mem::replace(&mut primed, true) {
                    continue;
                }
                if tx.send(item).await.is_err() {
                    break;
                }
            }
        });
        Ok(Box::pin(ReceiverStream::new(rx)))
    }

    async fn watch_container_states(&self) -> Result<Out<ContainerStatesResponse>, Status> {
        let (tx, rx) = mpsc::channel(4);
        let (policy, limit) = (self.policy(), self.state_listings.clone());
        tokio::spawn(async move {
            let mut last: Option<Vec<u8>> = None;
            loop {
                let listed = tokio::select! {
                    listed = list_states(policy.clone(), limit.clone()) => listed,
                    () = tx.closed() => return,
                };
                match listed {
                    Ok(out) if last.as_ref() != Some(&out.stdout) => {
                        let msg = parse_states(&out.stdout);
                        last = Some(out.stdout);
                        if tx.send(Ok(msg)).await.is_err() {
                            return;
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let _ = tx.send(Err(e)).await;
                        return;
                    }
                }
                tokio::select! { _ = tokio::time::sleep(Duration::from_secs(2)) => {}, _ = tx.closed() => return }
            }
        });
        Ok(Box::pin(ReceiverStream::new(rx)))
    }

    async fn shell(&self, open: ShellOpen, mut inbound: Inbound<ShellMessage>) -> Result<Out<ShellMessage>, Status> {
        if !self.config.allow_shell {
            return Err(Status::permission_denied("shell capability is disabled on this host"));
        }
        let shell = match open.shell.as_str() {
            "" => "sh",
            s @ ("sh" | "bash" | "ash" | "zsh") => s,
            other => {
                return Err(Status::permission_denied(format!(
                    "shell `{other}` is not allow-listed"
                )));
            }
        };
        let (cols, rows) = (open.cols as u16, open.rows as u16);
        if !open.container.is_empty() {
            let exec = docker::exec_shell(&self.policy(), &open.container, shell, cols, rows)
                .await
                .map_err(docker_unavailable)?;
            return Ok(container_shell(exec, inbound));
        }
        let resolved = ["/usr/local/bin", "/usr/bin", "/bin"]
            .iter()
            .map(|d| Path::new(d).join(shell))
            .find(|p| p.is_file());
        let Some(resolved) = resolved else {
            return Err(Status::unavailable(format!("`{shell}` not found")));
        };
        let (pty, mut events) = Pty::login_shell_with(&resolved, cols, rows, &open.env)
            .map_err(|e| Status::unavailable(format!("pty: {e}")))?;
        let pty = Arc::new(pty);
        let (tx, rx) = mpsc::channel::<Result<ShellMessage, Status>>(64);

        let out_tx = tx.clone();
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                let message = match ev {
                    PtyEvent::Output(data) => ShellMessage::Output(data),
                    PtyEvent::Exit(exit_code) => ShellMessage::Exit { exit_code },
                };
                if out_tx.send(Ok(message)).await.is_err() {
                    break;
                }
            }
        });
        let pty_in = pty.clone();
        tokio::spawn(async move {
            loop {
                let message = tokio::select! {
                    message = inbound.next() => message,
                    () = tx.closed() => break,
                };
                let Some(message) = message else { break };
                match message {
                    ShellMessage::Input(data) => {
                        // Waits while the program is not reading, but not past the client leaving.
                        let written = tokio::select! {
                            written = pty_in.write(data) => written,
                            () = tx.closed() => break,
                        };
                        if written.is_err() {
                            break;
                        }
                    }
                    ShellMessage::Resize { cols, rows } => {
                        let _ = pty_in.resize(cols as u16, rows as u16);
                    }
                    ShellMessage::Close => break,
                    _ => {}
                }
            }
            // Client went away or closed: reap the shell so it cannot outlive the session.
            pty_in.kill();
        });
        Ok(Box::pin(ReceiverStream::new(rx)))
    }

    async fn exec_task(&self, r: ExecTaskRequest) -> Result<Out<ExecTaskOutput>, Status> {
        let words = split_words(&r.command).ok_or_else(|| Status::invalid_argument("unbalanced quotes in command"))?;
        let Some((program, rest)) = words.split_first() else {
            return Err(Status::invalid_argument("empty command"));
        };
        let (program, mut args) = (program.clone(), rest.to_vec());
        let (program, args) = if r.container.is_empty() {
            (program, args)
        } else {
            let mut a = vec!["exec".to_string()];
            if !r.working_directory.is_empty() {
                a.extend(["-w".into(), r.working_directory.clone()]);
            }
            if !r.stdin.is_empty() {
                a.push("-i".into());
            }
            a.push(r.container.clone());
            a.push(program);
            a.append(&mut args);
            ("docker".to_string(), a)
        };
        exec::validate(
            &self.policy(),
            &ExecRequest {
                program: program.clone(),
                args: args.clone(),
                stdin: None,
                timeout_ms: None,
                stream: false,
                cwd: None,
            },
        )
        .map_err(|e| Status::permission_denied(e.to_string()))?;
        let stdin = (!r.stdin.is_empty()).then_some(r.stdin);
        let timeout = command_timeout(r.timeout_seconds);
        let policy = self.policy();
        let req = ExecRequest {
            program,
            args,
            stdin,
            timeout_ms: None,
            stream: true,
            cwd: None,
        };
        let log = OpLog::new(Transport::AgentRpc, StreamKind::ExecTask, &r.command_id).program(&req.program);
        self.run_command(r.command_id, r.detach, move |sink| {
            log.run(|| exec::run_streaming(&policy, &req, timeout, sink))
        })
    }

    async fn run_task(&self, r: RunTaskRequest) -> Result<Out<ExecTaskOutput>, Status> {
        if !self.config.allow_shell {
            return Err(Status::permission_denied("shell capability is disabled on this host"));
        }
        // Unimplemented starts nothing and has the panel run the task itself.
        let task =
            HostTask::from_wire(&r.stdin).ok_or_else(|| Status::unimplemented("this host does not know that task"))?;
        let timeout = command_timeout(r.timeout_seconds);
        let runtime = tokio::runtime::Handle::current();
        let mut log = OpLog::task(task.name(), &r.command_id);
        self.run_command(r.command_id, r.detach, move |sink| {
            let result = runtime.block_on(drive_task(task, timeout, sink, &mut log));
            log.ended(&result);
            log.write();
            result
        })
    }

    async fn attach_exec(&self, r: AttachExecRequest) -> Result<Out<ExecTaskOutput>, Status> {
        let job = self
            .jobs
            .get(&r.command_id)
            .ok_or_else(|| Status::not_found("this host keeps no such command"))?;
        Ok(Box::pin(job.attach(r.after_seq)))
    }

    async fn run_script(&self, r: RunScriptRequest) -> Result<Out<ExecTaskOutput>, Status> {
        if !self.config.allow_shell {
            return Err(Status::permission_denied("shell capability is disabled on this host"));
        }
        if r.script.is_empty() {
            return Err(Status::invalid_argument("empty script"));
        }
        let timeout = command_timeout(r.timeout_seconds);
        let log = OpLog::new(Transport::AgentRpc, StreamKind::RunScript, &r.command_id);
        self.run_command(r.command_id, r.detach, move |sink| {
            let stdin = (!r.stdin.is_empty()).then_some(r.stdin.as_slice());
            log.run(|| exec::run_script(&r.script, stdin, timeout, sink))
        })
    }

    async fn tail_unit_log(&self, r: TailUnitLogRequest) -> Result<Out<UnitLogChunk>, Status> {
        unit_log::tail(&self.config.unit_log_dir, r)
    }

    async fn write_unit_log(&self, r: WriteUnitLogRequest) -> Result<(), Status> {
        unit_log::write(&self.config.unit_log_dir, r).await
    }

    async fn apply_update(&self, header: UpdateHeader, data: Out<Vec<u8>>) -> Result<UpdateResult, Status> {
        let Some(updater) = &self.updater else {
            return Err(Status::failed_precondition("this host cannot replace its own binary"));
        };
        let _busy = updater
            .busy
            .try_lock()
            .map_err(|_| Status::aborted("an update is already running"))?;
        // Refused before the bytes are read, and again before the swap is scheduled.
        self.activity.check_idle()?;
        if header.total_size == 0 || header.total_size > MAX_UPDATE_BYTES {
            return Err(Status::resource_exhausted("update size is out of range"));
        }
        if header.sha256.len() != 64 || !header.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Status::invalid_argument("sha256 is required"));
        }
        let expected = header.sha256.to_ascii_lowercase();
        let staged = updater.layout.staged(&expected);
        let mut unfinished = Unfinished(Some(staged.clone()));
        receive_file(data, &staged, header.total_size, &expected, 0o755).await?;
        self.activity.reserve_swap()?;
        updater
            .layout
            .schedule(updater.supervisor.as_ref(), &expected)
            .await
            .map_err(|error| {
                self.activity.release_swap();
                Status::internal(error)
            })?;
        unfinished.0 = None;
        Ok(UpdateResult { sha256: expected })
    }

    async fn stream_container_stats(&self, r: StreamStatsRequest) -> Result<Out<StatsFrame>, Status> {
        let policy = Arc::new(self.policy());
        let cache = self.containers.clone();
        let (tx, rx) = mpsc::channel(16);
        let listings = self.snapshot_listings.clone();
        tokio::spawn(async move {
            let result = if r.stream {
                let frame = |json_line| Ok(StatsFrame { json_line });
                stats_stream::follow(policy, cache, r.container_ids, tx.clone(), frame)
                    .await
                    .map_err(Status::unavailable)
            } else {
                stream_stats_snapshot(&policy, &cache, &r.container_ids, &listings, &tx).await
            };
            if let Err(error) = result {
                let _ = tx.send(Err(error)).await;
            }
        });
        Ok(Box::pin(ReceiverStream::new(rx)))
    }

    async fn upload_file(&self, header: FileUploadHeader, data: Out<Vec<u8>>) -> Result<FileUploadResult, Status> {
        if header.total_size > self.config.max_upload_bytes {
            return Err(Status::resource_exhausted("file exceeds max_upload_bytes"));
        }
        let dest = safe_destination(&self.config.upload_roots, &header.destination)
            .filter(|dest| !is_protected_destination(&self.policy(), dest))
            .ok_or_else(|| Status::permission_denied("destination is outside the upload roots"))?;
        let parent = dest
            .parent()
            .ok_or_else(|| Status::invalid_argument("bad destination"))?;
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        static UPLOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let tmp = parent.join(format!(
            ".upload-{}-{}.part",
            std::process::id(),
            UPLOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut unfinished = Unfinished(Some(tmp.clone()));
        let written = receive_file(data, &tmp, header.total_size, &header.checksum_sha256, 0o644).await?;
        tokio::fs::rename(&tmp, &dest)
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        unfinished.0 = None;
        Ok(FileUploadResult {
            bytes_written: written,
            destination: dest.display().to_string(),
        })
    }
}

/// Writes exactly `total_size` bytes to `path`, rejecting a digest other than `sha256` when one is
/// given. The caller removes the file on failure.
async fn receive_file(
    mut chunks: impl Stream<Item = Result<Vec<u8>, Status>> + Unpin,
    path: &Path,
    total_size: u64,
    sha256: &str,
    mode: u32,
) -> Result<u64, Status> {
    let failed = |e: std::io::Error| Status::internal(e.to_string());
    let mut file = tokio::fs::File::create(path).await.map_err(failed)?;
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let mut written = 0u64;
    while let Some(data) = chunks.next().await {
        let data = data?;
        written += data.len() as u64;
        if written > total_size {
            return Err(Status::invalid_argument("received more bytes than declared"));
        }
        sha2::Digest::update(&mut hasher, &data);
        file.write_all(&data).await.map_err(failed)?;
    }
    if written != total_size {
        return Err(Status::data_loss("received fewer bytes than declared"));
    }
    let sum = hex::encode(sha2::Digest::finalize(hasher));
    if !sha256.is_empty() && !sha256.eq_ignore_ascii_case(&sum) {
        return Err(Status::data_loss("checksum mismatch"));
    }
    file.sync_all().await.map_err(failed)?;
    tokio::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode))
        .await
        .map_err(failed)?;
    Ok(written)
}

/// At most an hour; a minute when the caller names none.
fn command_timeout(seconds: u32) -> Duration {
    Duration::from_secs(u64::from(if seconds == 0 { 60 } else { seconds.min(3600) }))
}

const TASK_CANCEL_CHECK_EVERY: Duration = Duration::from_millis(100);

/// Runs a task to its end, one JSON line per event. Cancelling or running out of time drops the
/// task, which kills the command it is running.
async fn drive_task(
    task: HostTask,
    timeout: Duration,
    sink: &mut dyn exec::Sink,
    log: &mut OpLog,
) -> Result<i32, exec::ExecError> {
    let deadline = Instant::now() + timeout;
    sink.set_deadline(deadline);
    // Contained: nothing a task runs reaches the journal.
    let executor = CommandExecutor::Local(LocalExecutor::contained());
    let (events, mut emitted) = mpsc::unbounded_channel();
    let run = async move { host_tasks::dispatch(task, &executor, &events).await };
    tokio::pin!(run);
    let mut running = true;
    let mut check = tokio::time::interval(TASK_CANCEL_CHECK_EVERY);
    loop {
        tokio::select! {
            biased;
            event = emitted.recv() => {
                let Some(event) = event else { return Ok(0) };
                // A failed task still exits 0, so only its events say how it went.
                match event {
                    TaskEvent::Done { .. } => log.settled(Outcome::Ok),
                    TaskEvent::Error { .. } => log.settled(Outcome::Err),
                    _ => {}
                }
                let mut line = serde_json::to_vec(&event).map_err(|e| exec::ExecError::Spawn(e.to_string()))?;
                line.push(b'\n');
                if !sink.chunk(exec::Pipe::Stdout, &line) {
                    return Err(exec::ExecError::Cancelled);
                }
            }
            () = &mut run, if running => running = false,
            _ = check.tick() => {
                if sink.cancelled() {
                    return Err(exec::ExecError::Cancelled);
                }
                if Instant::now() >= deadline {
                    return Err(exec::ExecError::Timeout);
                }
            }
        }
    }
}

fn closing_frame(result: Result<i32, exec::ExecError>) -> ExecTaskOutput {
    let (kind, exit_code, error) = match result {
        Ok(exit) => (ExecTaskOutputKind::Exit, exit, String::new()),
        Err(error) => (ExecTaskOutputKind::Error, -1, error.to_string()),
    };
    ExecTaskOutput {
        kind,
        data: vec![],
        exit_code,
        error,
        seq: 0,
    }
}

fn output_frame(pipe: exec::Pipe, data: &[u8]) -> ExecTaskOutput {
    let kind = match pipe {
        exec::Pipe::Stdout => ExecTaskOutputKind::Stdout,
        exec::Pipe::Stderr => ExecTaskOutputKind::Stderr,
    };
    ExecTaskOutput {
        kind,
        data: data.to_vec(),
        exit_code: 0,
        error: String::new(),
        seq: 0,
    }
}

/// Fills a detached command's buffer; only an explicit cancel stops it early.
struct JobSink {
    job: Arc<Job>,
    deadline: Option<Instant>,
}

impl exec::Sink for JobSink {
    fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = Some(deadline);
    }

    fn chunk(&mut self, pipe: exec::Pipe, data: &[u8]) -> bool {
        self.job.push(output_frame(pipe, data), self.deadline)
    }

    fn cancelled(&self) -> bool {
        self.job.is_cancelled()
    }
}

const SHELL_CLEANUP: Duration = Duration::from_secs(10);

/// Carries a `Shell` stream over a Docker exec; the process is stopped when the client goes away.
fn container_shell(
    exec: ContainerSocketExecStream,
    mut inbound: impl Stream<Item = ShellMessage> + Send + Unpin + 'static,
) -> Out<ShellMessage> {
    let (input, requests) = mpsc::channel(64);
    let (events, mut outputs) = mpsc::channel(64);
    let (tx, rx) = mpsc::channel::<Result<ShellMessage, Status>>(64);

    let mut bridge = tokio::spawn(exec.bridge(requests, events, CommandExecutor::Local(LocalExecutor::new())));
    tokio::spawn(async move {
        loop {
            let event = tokio::select! {
                event = outputs.recv() => event,
                () = tx.closed() => None,
            };
            let message = match event {
                Some(ExecEvent::Output(data)) => ShellMessage::Output(data),
                Some(ExecEvent::Exit(exit_code)) => ShellMessage::Exit { exit_code },
                None => break,
            };
            if tx.send(Ok(message)).await.is_err() {
                break;
            }
        }
        drop((tx, outputs));
        // The bridge stops the process over the Engine API, which may never answer.
        if tokio::time::timeout(SHELL_CLEANUP, &mut bridge).await.is_err() {
            bridge.abort();
        }
    });
    tokio::spawn(async move {
        loop {
            // Once the exec has ended there is nothing left to feed.
            let message = tokio::select! {
                message = inbound.next() => message,
                () = input.closed() => break,
            };
            let Some(message) = message else { break };
            let next = match message {
                ShellMessage::Input(data) => ExecInput::Data(data),
                ShellMessage::Resize { cols, rows } => ExecInput::Resize {
                    cols: cols as u16,
                    rows: rows as u16,
                },
                ShellMessage::Close => break,
                _ => continue,
            };
            if input.send(next).await.is_err() {
                break;
            }
        }
    });
    Box::pin(ReceiverStream::new(rx))
}

/// Minimal shell-word splitting (single/double quotes, backslash); never invokes a shell.
fn split_words(s: &str) -> Option<Vec<String>> {
    let (mut words, mut cur, mut in_word) = (vec![], String::new(), false);
    let mut chars = s.chars();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => cur.push(chars.next()?),
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true
            }
            (None, '\\') => {
                cur.push(chars.next()?);
                in_word = true
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false
                }
            }
            (None, c) => {
                cur.push(c);
                in_word = true
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_word {
        words.push(cur)
    }
    Some(words)
}

/// Forwards output frames to the panel as the process writes them; a closed response stream
/// (panel cancelled or disconnected) cancels the command.
struct FrameSink {
    tx: mpsc::Sender<Result<ExecTaskOutput, Status>>,
    deadline: Option<Instant>,
}

impl exec::Sink for FrameSink {
    fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = Some(deadline);
    }

    fn chunk(&mut self, pipe: exec::Pipe, data: &[u8]) -> bool {
        let frame = output_frame(pipe, data);
        // Not `blocking_send`: a caller that stops reading must not hold the command past its time.
        let mut message = Ok(frame);
        loop {
            match self.tx.try_send(message) {
                Ok(()) => return true,
                Err(mpsc::error::TrySendError::Closed(_)) => return false,
                Err(mpsc::error::TrySendError::Full(unsent)) => message = unsent,
            }
            if self.deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn cancelled(&self) -> bool {
        self.tx.is_closed()
    }
}
