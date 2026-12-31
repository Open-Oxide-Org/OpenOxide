//! Pure port of Dokploy's `swarm-update.ts`, how to read `docker service inspect` snapshots, and
//! the one polling step the panel and a manager's host both take while a rollout converges.

use std::time::Duration;

use os::docker::core::types::UpdateState;
use os::docker::handles::services::ServiceVersion;
use os::docker::{DockerCli, TaskState, TaskSummary};
use os::exec::ExecError;
use serde_json::Value;

use crate::services::deploy::compose::swarm_failure_message as failure_message;
use crate::tasks::deploy::compose::SWARM_POLL_MS;

/// Polls with a task list that never settles are reported as unschedulable after this many.
const UNSCHEDULABLE_POLLS: u32 = 8;

/// A read that takes this long means the manager is gone, long before the transport gives up.
const READ_TIMEOUT: Duration = Duration::from_secs(45);

pub const SUPERSEDED: &str = "Swarm service update was superseded by another operation";

/// The parts of `docker service inspect` the convergence loop reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceSnapshot {
    pub version_index: u64,
    pub update_state: Option<String>,
    pub update_message: Option<String>,
    pub update_started_at: Option<String>,
    pub force_update: Option<u64>,
}

impl ServiceSnapshot {
    pub fn from_inspect(inspect: &Value) -> Self {
        let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
        let status = inspect.get("UpdateStatus");
        Self {
            version_index: inspect.pointer("/Version/Index").and_then(Value::as_u64).unwrap_or(0),
            update_state: text(status.and_then(|s| s.get("State"))),
            update_message: text(status.and_then(|s| s.get("Message"))),
            update_started_at: text(status.and_then(|s| s.get("StartedAt"))),
            force_update: inspect
                .pointer("/Spec/TaskTemplate/ForceUpdate")
                .and_then(Value::as_u64),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskInfo {
    pub version_index: u64,
    pub force_update: Option<u64>,
    pub state: TaskState,
    pub err: Option<String>,
    pub message: Option<String>,
    pub exit_code: Option<i64>,
}

impl TaskInfo {
    pub fn from_task(task: &Value) -> Self {
        let text = |pointer: &str| task.pointer(pointer).and_then(Value::as_str).map(str::to_owned);
        Self {
            version_index: task.pointer("/Version/Index").and_then(Value::as_u64).unwrap_or(0),
            force_update: task.pointer("/Spec/ForceUpdate").and_then(Value::as_u64),
            state: TaskState::parse(&text("/Status/State").unwrap_or_default()),
            err: text("/Status/Err"),
            message: text("/Status/Message"),
            exit_code: task.pointer("/Status/ContainerStatus/ExitCode").and_then(Value::as_i64),
        }
    }

    pub fn is_running(&self) -> bool {
        self.state == TaskState::Running
    }

    pub fn is_complete(&self) -> bool {
        self.state == TaskState::Complete
    }

    pub fn has_failed(&self) -> bool {
        matches!(
            self.state,
            TaskState::Failed | TaskState::Rejected | TaskState::Orphaned
        )
    }
}

/// First deploys and global services report no `UpdateStatus`; they are done when every task runs.
pub fn all_tasks_running(tasks: &[TaskInfo]) -> bool {
    !tasks.is_empty() && tasks.iter().all(TaskInfo::is_running)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobProgress {
    Running,
    Completed,
    Failed,
}

/// Jobs report no `UpdateStatus` and their tasks exit, so they are judged by the tasks of the
/// current run. `completions` is `None` for a global job, where every task has to complete. Jobs
/// restart nothing, so one failed task means the run cannot finish.
pub fn job_progress(tasks: &[TaskInfo], completions: Option<u64>) -> JobProgress {
    if tasks.iter().any(TaskInfo::has_failed) {
        return JobProgress::Failed;
    }
    let completed = tasks.iter().filter(|task| task.is_complete()).count();
    let wanted = completions.map_or(tasks.len(), |count| count as usize);
    if completed > 0 && completed >= wanted {
        JobProgress::Completed
    } else {
        JobProgress::Running
    }
}

/// True when Swarm reports no rollout to wait for: a new service, an unchanged version, or a bumped
/// version with no `UpdateStatus` (spec-only edit, e.g. `UpdateConfig`, that replaces no task).
pub fn no_rollout_reported(previous_version: u64, snapshot: &ServiceSnapshot) -> bool {
    previous_version == 0 || snapshot.version_index <= previous_version || snapshot.update_state.is_none()
}

/// Newest failed/rejected/orphaned task of this update, as `"<err>, exit code N"`.
pub fn latest_task_failure(tasks: &[TaskInfo], expected_force_update: u64) -> Option<String> {
    let task = tasks
        .iter()
        .filter(|task| task.force_update == Some(expected_force_update) && task.has_failed())
        .max_by_key(|task| task.version_index)?;
    let detail = [task.err.as_deref(), task.message.as_deref()]
        .into_iter()
        .flatten()
        .find(|text| !text.is_empty());
    let exit = task.exit_code.map(|code| format!("exit code {code}"));
    let parts: Vec<String> = detail.map(str::to_owned).into_iter().chain(exit).collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

pub fn timeout_message(timeout_ms: u64, last_state: &str) -> String {
    let seconds = (timeout_ms as f64 / 1_000.0).round() as u64;
    format!("Swarm service update did not finish within {seconds} seconds (last state: {last_state})")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    /// Keep polling.
    Waiting,
    Completed,
    /// Paused or rolled back; collect the latest task failure and call [`failure_message`].
    Failed {
        state: UpdateState,
        message: Option<String>,
    },
}

/// One rollout's gating state: ignores snapshots from before the update and detects takeovers.
#[derive(Debug, Clone)]
pub struct Tracker {
    pub previous_version: u64,
    pub expected_force_update: u64,
    pub timeout_ms: u64,
    last_state: String,
    operation_started_at: Option<String>,
}

impl Tracker {
    pub fn new(previous_version: u64, expected_force_update: u64, timeout_ms: u64) -> Self {
        Self {
            previous_version,
            expected_force_update,
            timeout_ms,
            last_state: "pending".into(),
            operation_started_at: None,
        }
    }

    pub fn last_state(&self) -> &str {
        &self.last_state
    }

    pub fn expired(&self, elapsed_ms: u64) -> bool {
        elapsed_ms >= self.timeout_ms
    }

    pub fn timeout_message(&self) -> String {
        timeout_message(self.timeout_ms, &self.last_state)
    }

    /// [`timeout_message`](Self::timeout_message) plus why the tasks kept failing, such as an image
    /// that does not exist, which Swarm retries until the deadline.
    pub fn timeout_message_with(&self, task_failure: Option<&str>) -> String {
        let mut out = self.timeout_message();
        if let Some(failure) = task_failure.filter(|f| !f.is_empty()) {
            out.push_str(&format!(". Latest task failure: {failure}"));
        }
        out
    }

    pub fn observe(&mut self, snapshot: &ServiceSnapshot) -> Result<Observation, &'static str> {
        if snapshot.version_index <= self.previous_version {
            return Ok(Observation::Waiting);
        }
        let state = snapshot.update_state.as_deref();
        self.last_state = state.unwrap_or("pending").to_owned();

        // Swarm clears `UpdateStatus` when it accepts a spec and writes `StartedAt` later, so the
        // operation is only identified once a start time shows up.
        match &self.operation_started_at {
            None => {
                let expected_update = snapshot.force_update == Some(self.expected_force_update);
                let rollback = state.is_some_and(|s| s.starts_with("rollback_"));
                if !expected_update && !rollback {
                    return Err(SUPERSEDED);
                }
                self.operation_started_at.clone_from(&snapshot.update_started_at);
            }
            Some(_) if self.operation_started_at != snapshot.update_started_at => return Err(SUPERSEDED),
            Some(_) => {}
        }

        let Some(state) = state.map(UpdateState::parse) else {
            return Ok(Observation::Waiting);
        };
        if state.is_success() {
            Ok(Observation::Completed)
        } else if state.is_failure() {
            Ok(Observation::Failed {
                state,
                message: snapshot.update_message.clone(),
            })
        } else {
            Ok(Observation::Waiting)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converged {
    pub version: u64,
    pub state: String,
}

/// Only Docker saying the service does not exist makes it new: an abandoned rollout removes the stack
/// of a new service, so any other failure must stop the deploy while nothing has been changed.
pub async fn swarm_previous(docker: &DockerCli, service: &str) -> Result<ServiceVersion, String> {
    let services = docker.services();
    let read = services.version_state(service);
    let state = tokio::time::timeout(READ_TIMEOUT, read)
        .await
        .unwrap_or(Err(ExecError::Timeout {
            seconds: READ_TIMEOUT.as_secs(),
        }));
    match state {
        Ok(None) => Ok(ServiceVersion::default()),
        Ok(Some(previous)) if !previous.is_new() => Ok(previous),
        Ok(Some(_)) => Err(format!(
            "Docker described no version of {service}, so it is unknown whether it exists. Nothing was deployed."
        )),
        Err(error) => Err(format!(
            "Could not check whether {service} already runs, so nothing was deployed: {error}"
        )),
    }
}

pub fn task_info(row: &TaskSummary, expected_force_update: u64) -> TaskInfo {
    let error = row.error.trim();
    TaskInfo {
        version_index: 0,
        // `service ps` cannot say which update created a task; failures shown belong to this one.
        force_update: Some(expected_force_update),
        state: row.state(),
        err: (!error.is_empty()).then(|| error.to_owned()),
        message: None,
        exit_code: None,
    }
}

/// A failed read is an error, never an empty list: no tasks reads as converged at zero replicas.
pub async fn swarm_task_rows(docker: &DockerCli, service: &str) -> Result<Vec<TaskSummary>, String> {
    let services = docker.services();
    let read = services.ps(service).no_trunc().run_json();
    let failed = |reason: String| format!("docker service ps failed: {reason}");
    match tokio::time::timeout(READ_TIMEOUT, read).await {
        Ok(rows) => rows.map_err(|error| failed(error.to_string())),
        Err(_) => Err(failed(format!("no answer in {}s", READ_TIMEOUT.as_secs()))),
    }
}

pub async fn swarm_inspect(docker: &DockerCli, service: &str) -> Result<Value, ExecError> {
    tokio::time::timeout(READ_TIMEOUT, docker.services().inspect_raw(service))
        .await
        .unwrap_or(Err(ExecError::Timeout {
            seconds: READ_TIMEOUT.as_secs(),
        }))
}

/// Tasks the scheduler still wants running.
pub fn wanted_tasks(rows: &[TaskSummary]) -> Vec<&TaskSummary> {
    rows.iter()
        .filter(|row| row.desired_state.eq_ignore_ascii_case("running"))
        .collect()
}

/// Tasks of a job's current run; those of earlier runs are no longer wanted complete.
fn job_tasks(rows: &[TaskSummary]) -> Vec<&TaskSummary> {
    rows.iter()
        .filter(|row| row.desired_state.to_ascii_lowercase().starts_with("complete"))
        .collect()
}

fn unschedulable(live: &[&TaskSummary]) -> Option<String> {
    live.iter()
        .find(|row| row.error.contains("no suitable node"))
        .map(|row| row.error.trim().to_owned())
}

/// What one poll of a rollout found.
pub struct Poll {
    /// A line for the deployment log, before the outcome is acted on.
    pub log: Option<String>,
    /// `Ok(None)` to keep polling.
    pub outcome: Result<Option<Converged>, String>,
}

/// One rollout being waited for, a poll at a time.
pub struct Watch {
    service: String,
    replicas: u64,
    job: bool,
    completions: Option<u64>,
    before: ServiceVersion,
    tracker: Tracker,
    settled: u32,
    stuck: u32,
    reported: String,
    job_seen: (JobProgress, u32),
}

impl Watch {
    /// `completions` is `None` for anything but a replicated job.
    pub fn new(
        service: &str,
        replicas: u64,
        job: bool,
        completions: Option<u64>,
        timeout_ms: u64,
        before: ServiceVersion,
    ) -> Self {
        Self {
            service: service.to_owned(),
            replicas,
            job,
            completions,
            before,
            tracker: Tracker::new(before.version, before.force_update, timeout_ms),
            settled: 0,
            stuck: 0,
            reported: String::new(),
            job_seen: (JobProgress::Running, 0),
        }
    }

    pub fn expired(&self, elapsed: Duration) -> bool {
        self.tracker.expired(elapsed.as_millis() as u64)
    }

    pub fn interval() -> Duration {
        Duration::from_millis(SWARM_POLL_MS)
    }

    /// Reads the tasks and judges them with `inspect`, the service as just inspected.
    pub async fn poll(&mut self, docker: &DockerCli, inspect: &Value, elapsed: Duration) -> Poll {
        let mut log = None;
        let outcome = self.judge(docker, inspect, elapsed, &mut log).await;
        Poll { log, outcome }
    }

    async fn judge(
        &mut self,
        docker: &DockerCli,
        inspect: &Value,
        elapsed: Duration,
        log: &mut Option<String>,
    ) -> Result<Option<Converged>, String> {
        let snapshot = ServiceSnapshot::from_inspect(inspect);
        let converged = |snapshot: &ServiceSnapshot| {
            Ok(Some(Converged {
                version: snapshot.version_index,
                state: "completed".into(),
            }))
        };
        let force_update = self.before.force_update;
        let rows = match swarm_task_rows(docker, &self.service).await {
            Ok(rows) => rows,
            Err(error) => {
                // Swarm's own verdict on an update stands without the task list.
                match self.tracker.observe(&snapshot).map_err(str::to_owned)? {
                    Observation::Completed => return converged(&snapshot),
                    Observation::Failed { state, message } => {
                        return Err(failure_message(&state, message.as_deref(), None));
                    }
                    Observation::Waiting => {}
                }
                if self.expired(elapsed) {
                    return Err(self.tracker.timeout_message_with(Some(&error)));
                }
                if self.reported != error {
                    *log = Some(error.clone());
                    self.reported = error;
                }
                self.settled = 0;
                return Ok(None);
            }
        };
        let live = if self.job {
            job_tasks(&rows)
        } else {
            wanted_tasks(&rows)
        };
        let infos: Vec<TaskInfo> = live.iter().map(|row| task_info(row, force_update)).collect();

        let observation = self.tracker.observe(&snapshot).map_err(str::to_owned)?;
        let progress = if self.job {
            format!(
                "job: {}/{} tasks complete",
                infos.iter().filter(|task| task.is_complete()).count(),
                self.completions.unwrap_or(infos.len() as u64)
            )
        } else {
            format!(
                "{}: {}/{} tasks running",
                snapshot.update_state.as_deref().unwrap_or("pending"),
                infos.iter().filter(|task| task.is_running()).count(),
                self.replicas.max(infos.len() as u64)
            )
        };
        if progress != self.reported {
            *log = Some(format!("Convergence {progress}"));
            self.reported = progress;
        }
        match observation {
            Observation::Completed => return converged(&snapshot),
            Observation::Failed { state, message } => {
                let every: Vec<TaskInfo> = rows.iter().map(|row| task_info(row, force_update)).collect();
                let failure = latest_task_failure(&every, force_update);
                return Err(failure_message(&state, message.as_deref(), failure.as_deref()));
            }
            Observation::Waiting => {}
        }

        // First deploys, unchanged stacks and spec-only edits (a bumped version whose tasks need no
        // replacement) never report an `UpdateStatus`; they are done when every task runs.
        let quiet = !self.job && no_rollout_reported(self.before.version, &snapshot);
        if self.job {
            // Seen twice in a row, since right after a redeploy the previous run is still listed.
            let seen = job_progress(&infos, self.completions);
            self.job_seen = (
                seen,
                if seen == self.job_seen.0 {
                    self.job_seen.1 + 1
                } else {
                    1
                },
            );
            match self.job_seen {
                (JobProgress::Completed, 2..) => return converged(&snapshot),
                (JobProgress::Failed, 2..) => {
                    let failure = latest_task_failure(&infos, force_update);
                    return Err(format!(
                        "Swarm job {} failed{}",
                        self.service,
                        failure.map(|failure| format!(": {failure}")).unwrap_or_default()
                    ));
                }
                _ => {}
            }
        }
        if quiet && self.replicas == 0 {
            return converged(&snapshot);
        }
        if quiet && all_tasks_running(&infos) && !UpdateState::parse(self.tracker.last_state()).is_in_progress() {
            self.settled += 1;
            if self.settled >= 2 {
                return converged(&snapshot);
            }
        } else {
            self.settled = 0;
        }

        if let Some(reason) = unschedulable(&live) {
            self.stuck += 1;
            if self.stuck >= UNSCHEDULABLE_POLLS {
                return Err(format!(
                    "Swarm cannot place a task of {}: {reason}. Check the placement constraints and node availability.",
                    self.service
                ));
            }
        } else {
            self.stuck = 0;
        }

        if self.expired(elapsed) {
            let every: Vec<TaskInfo> = rows.iter().map(|row| task_info(row, force_update)).collect();
            let failure = latest_task_failure(&every, force_update);
            return Err(self.tracker.timeout_message_with(failure.as_deref()));
        }
        Ok(None)
    }
}
