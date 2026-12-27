//! Waiting for a Swarm rollout and undoing an abandoned one; the sibling of the standalone
//! `roll_out`, driven by the pure rules in [`super::converge`].

use std::time::Duration;

/// What the service looked like before the rollout touched it.
pub use os::docker::handles::services::ServiceVersion as Previous;
use os::docker::{DockerCli, TaskState, TaskSummary};
use os::exec::ExecError;
use serde_json::Value;
use tokio::time::Instant;

use super::converge::{
    DEFAULT_POLL_INTERVAL_MS, JobProgress, Observation, ServiceSnapshot, TaskInfo, Tracker, UpdateState,
    all_tasks_running, failure_message, job_progress, latest_task_failure, no_rollout_reported, update_timeout_ms,
};
use super::settings::{ModeKind, SwarmSettings};
use crate::jobs::deploy_log::DeployLog;
use crate::models::Server;
use crate::services::deploy::rollout::Swap;
use crate::services::swarm;

/// Polls with a task list that never settles are reported as unschedulable after this many.
const UNSCHEDULABLE_POLLS: u32 = 8;

/// A read that takes this long means the manager is gone, long before the transport gives up.
const READ_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converged {
    pub version: u64,
    pub state: String,
}

/// Only Docker saying the service does not exist makes it new: [`abandon`] removes the stack of a new
/// service, so any other failure must stop the deploy while nothing has been changed.
pub async fn previous(docker: &DockerCli, service: &str) -> Result<Previous, String> {
    let services = docker.services();
    let read = services.version_state(service);
    let state = tokio::time::timeout(READ_TIMEOUT, read)
        .await
        .unwrap_or(Err(ExecError::Timeout {
            seconds: READ_TIMEOUT.as_secs(),
        }));
    match state {
        Ok(None) => Ok(Previous::default()),
        Ok(Some(previous)) if !previous.is_new() => Ok(previous),
        Ok(Some(_)) => Err(format!(
            "Docker described no version of {service}, so it is unknown whether it exists. Nothing was deployed."
        )),
        Err(error) => Err(format!(
            "Could not check whether {service} already runs, so nothing was deployed: {error}"
        )),
    }
}

fn poll_interval() -> Duration {
    Duration::from_millis(DEFAULT_POLL_INTERVAL_MS)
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
async fn task_rows(docker: &DockerCli, service: &str) -> Result<Vec<TaskSummary>, String> {
    let services = docker.services();
    let read = services.ps(service).no_trunc().run_json();
    let failed = |reason: String| format!("docker service ps failed: {reason}");
    match tokio::time::timeout(READ_TIMEOUT, read).await {
        Ok(rows) => rows.map_err(|error| failed(error.to_string())),
        Err(_) => Err(failed(format!("no answer in {}s", READ_TIMEOUT.as_secs()))),
    }
}

async fn inspect_service(docker: &DockerCli, service: &str) -> Result<Value, ExecError> {
    tokio::time::timeout(READ_TIMEOUT, docker.services().inspect_raw(service))
        .await
        .unwrap_or(Err(ExecError::Timeout {
            seconds: READ_TIMEOUT.as_secs(),
        }))
}

/// Tasks the scheduler still wants running.
fn wanted(rows: &[TaskSummary]) -> Vec<&TaskSummary> {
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

/// Blocks until the service converged, rolled back, paused or timed out. When the manager stops
/// answering, another manager of its cluster takes over the watching and `docker` is replaced with
/// its client. Nothing is deployed again.
pub async fn wait(
    manager: &Server,
    docker: &mut DockerCli,
    service: &str,
    settings: &SwarmSettings,
    replicas: u64,
    before: Previous,
    log: &mut DeployLog,
) -> Result<Converged, String> {
    let timeout = update_timeout_ms(
        settings.update_config.as_ref(),
        settings.rollback_config.as_ref(),
        replicas,
    );
    let mut tracker = Tracker::new(before.version, before.force_update, timeout);
    let started = Instant::now();
    let (mut settled, mut stuck, mut reported) = (0u32, 0u32, String::new());
    let kind = settings.mode_kind();
    let completions = (kind == ModeKind::ReplicatedJob).then(|| settings.job_completions());
    let mut job_seen = (JobProgress::Running, 0u32);
    let mut manager = manager.clone();
    let mut lost = false;

    loop {
        let raw = match inspect_service(docker, service).await {
            Ok(raw) => raw,
            Err(error) if swarm::manager_unreachable(&error) => {
                if tracker.expired(started.elapsed().as_millis() as u64) {
                    return Err(format!(
                        "Lost the connection to the Swarm managers while waiting for {service}, so its result is unknown. The cluster carries on with the rollout: {error}"
                    ));
                }
                if !lost {
                    log.step(format!("Lost the connection to {}: {error}", manager.name))
                        .await;
                    lost = true;
                }
                // With no manager to take over yet, the next poll asks again.
                if let Ok((next, client)) = swarm::control(&manager).await {
                    if next.id != manager.id {
                        log.step(format!("Watching the rollout through {}", next.name)).await;
                        lost = false;
                    }
                    manager = next;
                    *docker = client;
                }
                tokio::time::sleep(poll_interval()).await;
                continue;
            }
            Err(error) => return Err(format!("docker service inspect failed: {error}")),
        };
        lost = false;
        let snapshot = ServiceSnapshot::from_inspect(&raw);
        let rows = match task_rows(docker, service).await {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(service, %error, "swarm tasks could not be read");
                // Swarm's own verdict on an update stands without the task list.
                match tracker.observe(&snapshot).map_err(str::to_owned)? {
                    Observation::Completed => {
                        return Ok(Converged {
                            version: snapshot.version_index,
                            state: "completed".into(),
                        });
                    }
                    Observation::Failed { state, message } => {
                        return Err(failure_message(&state, message.as_deref(), None));
                    }
                    Observation::Waiting => {}
                }
                if tracker.expired(started.elapsed().as_millis() as u64) {
                    return Err(tracker.timeout_message_with(Some(&error)));
                }
                if reported != error {
                    log.step(error.clone()).await;
                    reported = error;
                }
                settled = 0;
                tokio::time::sleep(poll_interval()).await;
                continue;
            }
        };
        let live = if kind.is_job() { job_tasks(&rows) } else { wanted(&rows) };
        let infos: Vec<TaskInfo> = live.iter().map(|row| task_info(row, before.force_update)).collect();

        let observation = tracker.observe(&snapshot).map_err(str::to_owned)?;
        let progress = if kind.is_job() {
            format!(
                "job: {}/{} tasks complete",
                infos.iter().filter(|task| task.is_complete()).count(),
                completions.unwrap_or(infos.len() as u64)
            )
        } else {
            format!(
                "{}: {}/{} tasks running",
                snapshot.update_state.as_deref().unwrap_or("pending"),
                infos.iter().filter(|task| task.is_running()).count(),
                replicas.max(infos.len() as u64)
            )
        };
        if progress != reported {
            log.step(format!("Convergence {progress}")).await;
            reported = progress;
        }
        match observation {
            Observation::Completed => {
                return Ok(Converged {
                    version: snapshot.version_index,
                    state: "completed".into(),
                });
            }
            Observation::Failed { state, message } => {
                let every: Vec<TaskInfo> = rows.iter().map(|row| task_info(row, before.force_update)).collect();
                let failure = latest_task_failure(&every, before.force_update);
                return Err(failure_message(&state, message.as_deref(), failure.as_deref()));
            }
            Observation::Waiting => {}
        }

        // First deploys, unchanged stacks and spec-only edits (a bumped version whose tasks need no
        // replacement) never report an `UpdateStatus`; they are done when every task runs.
        let quiet = !kind.is_job() && no_rollout_reported(before.version, &snapshot);
        if kind.is_job() {
            // Seen twice in a row, since right after a redeploy the previous run is still listed.
            let seen = job_progress(&infos, completions);
            job_seen = (seen, if seen == job_seen.0 { job_seen.1 + 1 } else { 1 });
            match job_seen {
                (JobProgress::Completed, 2..) => {
                    return Ok(Converged {
                        version: snapshot.version_index,
                        state: "completed".into(),
                    });
                }
                (JobProgress::Failed, 2..) => {
                    let failure = latest_task_failure(&infos, before.force_update);
                    return Err(format!(
                        "Swarm job {service} failed{}",
                        failure.map(|failure| format!(": {failure}")).unwrap_or_default()
                    ));
                }
                _ => {}
            }
        }
        if quiet && replicas == 0 {
            return Ok(Converged {
                version: snapshot.version_index,
                state: "completed".into(),
            });
        }
        if quiet && all_tasks_running(&infos) && !UpdateState::parse(tracker.last_state()).is_in_progress() {
            settled += 1;
            if settled >= 2 {
                return Ok(Converged {
                    version: snapshot.version_index,
                    state: "completed".into(),
                });
            }
        } else {
            settled = 0;
        }

        if let Some(reason) = unschedulable(&live) {
            stuck += 1;
            if stuck >= UNSCHEDULABLE_POLLS {
                return Err(format!(
                    "Swarm cannot place a task of {service}: {reason}. Check the placement constraints and node availability."
                ));
            }
        } else {
            stuck = 0;
        }

        if tracker.expired(started.elapsed().as_millis() as u64) {
            let every: Vec<TaskInfo> = rows.iter().map(|row| task_info(row, before.force_update)).collect();
            let failure = latest_task_failure(&every, before.force_update);
            return Err(tracker.timeout_message_with(failure.as_deref()));
        }
        tokio::time::sleep(poll_interval()).await;
    }
}

/// Undoes a rollout that was cancelled or timed out, and says what it did.
pub(crate) async fn abandon(
    docker: &DockerCli,
    stack: &str,
    service: &str,
    swap: &Swap,
) -> Result<Option<&'static str>, String> {
    match swap.stage() {
        Swap::SWARM_FIRST => {
            docker
                .stacks()
                .remove(stack)
                .run()
                .await
                .map_err(|e| format!("docker stack rm failed: {e}"))?;
            Ok(Some("Removed the new Swarm stack"))
        }
        Swap::SWARM_UPDATING => {
            let inspect = docker
                .services()
                .inspect(service)
                .await
                .map_err(|e| format!("docker service inspect failed: {e}"))?;
            let updating = inspect
                .update_status
                .is_some_and(|status| UpdateState::parse(&status.state).is_in_progress());
            if !updating {
                return Ok(None);
            }
            docker
                .services()
                .rollback(service)
                .detach()
                .run()
                .await
                .map_err(|e| format!("docker service rollback failed: {e}"))?;
            Ok(Some("Rolled the Swarm service back to its previous spec"))
        }
        _ => Ok(None),
    }
}

/// A task of a Swarm service as the panel shows it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Task {
    pub id: String,
    pub name: String,
    pub image: String,
    /// Hostname of the node the task is scheduled on.
    pub node: String,
    pub desired_state: String,
    pub current_state: String,
    pub error: String,
}

pub async fn tasks(docker: &DockerCli, service: &str) -> Result<Vec<Task>, String> {
    let rows = docker
        .services()
        .ps(service)
        .no_trunc()
        .run_json()
        .await
        .map_err(|e| format!("docker service ps failed: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|row| Task {
            id: row.id,
            name: row.name,
            image: row.image,
            node: row.node,
            desired_state: row.desired_state,
            current_state: row.current_state,
            error: row.error,
        })
        .collect())
}

/// Polls until `replicas` tasks run or `budget` is spent; `Ok(false)` means still converging.
pub async fn wait_replicas(docker: &DockerCli, service: &str, replicas: u64, budget: Duration) -> Result<bool, String> {
    let started = Instant::now();
    loop {
        let read = task_rows(docker, service).await;
        if let Ok(rows) = &read {
            let live = wanted(rows);
            let running = live.iter().filter(|row| row.state() == TaskState::Running).count() as u64;
            if running == replicas && live.len() as u64 == replicas {
                return Ok(true);
            }
        }
        if let Err(error) = &read {
            tracing::warn!(service, %error, "swarm tasks could not be read");
        }
        if started.elapsed() >= budget {
            return read.map(|_| false);
        }
        tokio::time::sleep(poll_interval()).await;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackProgress {
    Completed,
    Paused(String),
    /// Budget spent while the rollback was still running.
    Running,
}

/// Waits for an explicit `service rollback`, where `rollback_completed` is the success state.
pub async fn wait_rollback(docker: &DockerCli, service: &str, budget: Duration) -> Result<RollbackProgress, String> {
    let started = Instant::now();
    loop {
        let inspect = docker
            .services()
            .inspect(service)
            .await
            .map_err(|e| format!("docker service inspect failed: {e}"))?;
        if let Some(status) = inspect.update_status {
            match UpdateState::parse(&status.state) {
                UpdateState::RollbackCompleted => return Ok(RollbackProgress::Completed),
                UpdateState::RollbackPaused => return Ok(RollbackProgress::Paused(status.message)),
                _ => {}
            }
        }
        if started.elapsed() >= budget {
            return Ok(RollbackProgress::Running);
        }
        tokio::time::sleep(poll_interval()).await;
    }
}

/// Whether Docker kept a previous spec to roll back to.
pub async fn has_previous_spec(docker: &DockerCli, service: &str) -> Result<bool, String> {
    let raw = docker
        .services()
        .inspect_raw(service)
        .await
        .map_err(|e| format!("docker service inspect failed: {e}"))?;
    Ok(!raw["PreviousSpec"].is_null())
}

/// The replica count Docker currently holds for `service`; `None` for global services and jobs.
pub async fn spec_replicas(docker: &DockerCli, service: &str) -> Result<Option<i32>, String> {
    let raw = docker
        .services()
        .inspect_raw(service)
        .await
        .map_err(|e| format!("docker service inspect failed: {e}"))?;
    Ok(raw["Spec"]["Mode"]["Replicated"]["Replicas"]
        .as_i64()
        .and_then(|replicas| i32::try_from(replicas).ok()))
}
