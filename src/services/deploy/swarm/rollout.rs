//! Waiting for a Swarm rollout and undoing an abandoned one; the sibling of the standalone
//! `roll_out`, driven by the pure rules in [`super::converge`].

use std::time::Duration;

pub use host_tasks::{Converged, swarm_previous as previous, task_info};
use host_tasks::{Watch, swarm_inspect, swarm_task_rows, wanted_tasks};
/// What the service looked like before the rollout touched it.
pub use os::docker::handles::services::ServiceVersion as Previous;
use os::docker::{DockerCli, TaskState};
use tokio::time::Instant;

use super::converge::{UpdateState, update_timeout_ms};
use super::settings::{ModeKind, SwarmSettings};
use crate::jobs::deploy_log::DeployLog;
use crate::models::Server;
use crate::services::deploy::rollout::Swap;
use crate::services::swarm;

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
    let kind = settings.mode_kind();
    let completions = (kind == ModeKind::ReplicatedJob).then(|| settings.job_completions());
    let mut watch = Watch::new(service, replicas, kind.is_job(), completions, timeout, before);
    let started = Instant::now();
    let mut manager = manager.clone();
    let mut lost = false;

    loop {
        let raw = match swarm_inspect(docker, service).await {
            Ok(raw) => raw,
            Err(error) if swarm::manager_unreachable(&error) => {
                if watch.expired(started.elapsed()) {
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
                tokio::time::sleep(Watch::interval()).await;
                continue;
            }
            Err(error) => return Err(format!("docker service inspect failed: {error}")),
        };
        lost = false;
        let poll = watch.poll(docker, &raw, started.elapsed()).await;
        if let Some(line) = poll.log {
            log.step(line).await;
        }
        if let Some(converged) = poll.outcome? {
            return Ok(converged);
        }
        tokio::time::sleep(Watch::interval()).await;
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
        let read = swarm_task_rows(docker, service).await;
        if let Ok(rows) = &read {
            let live = wanted_tasks(rows);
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
        tokio::time::sleep(Watch::interval()).await;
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
        tokio::time::sleep(Watch::interval()).await;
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
