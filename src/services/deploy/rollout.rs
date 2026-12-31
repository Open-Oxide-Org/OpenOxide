use os::OsCli;
use os::docker::DockerCli;
use os::docker::query::filter::ContainerFilter;
use os::exec::CommandExecutor;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use super::compose_restore::ComposeUndo;
use super::rollout_task;
use super::swarm::rollout::Previous;
use crate::config::timeouts::Timeouts;
use crate::services::server::executor::ServerExecutor;
use host_tasks::{RolloutStage, restore_previous, start_previous, trial_name};

/// What a rollout in progress has changed on the host, so an abandoned one can be undone.
#[derive(Default)]
pub(crate) struct Swap {
    /// Set for a deployment, whose host tasks a later one may have to stop.
    service_id: Option<u64>,
    stage: AtomicU8,
    host_task: Mutex<Option<(ServerExecutor, String)>>,
    /// Deploy keys written to hosts, with the executor that wrote each.
    keys: Mutex<Vec<(CommandExecutor, String)>>,
    compose: Mutex<Option<Arc<ComposeUndo>>>,
    swarm_before: Mutex<Option<Previous>>,
}

impl Swap {
    const IDLE: u8 = 0;
    const REPLACING: u8 = 1;
    const FIRST: u8 = 2;
    /// A Swarm service is being updated; cancelling rolls it back.
    pub(crate) const SWARM_UPDATING: u8 = 3;
    /// A Swarm stack is being created for the first time; cancelling removes it.
    pub(crate) const SWARM_FIRST: u8 = 4;
    /// A trial container is running next to the live one, which is untouched.
    const TRIAL: u8 = 5;

    pub(crate) fn for_service(service_id: u64) -> Self {
        Self {
            service_id: Some(service_id),
            ..Self::default()
        }
    }

    pub(super) fn service_id(&self) -> Option<u64> {
        self.service_id
    }

    pub(super) fn mark_rollout(&self, stage: RolloutStage) {
        self.set(match stage {
            RolloutStage::Idle => Self::IDLE,
            RolloutStage::Trial => Self::TRIAL,
            RolloutStage::Replacing => Self::REPLACING,
            RolloutStage::First => Self::FIRST,
            RolloutStage::SwarmFirst => {
                self.set_swarm_before(Previous::default());
                Self::SWARM_FIRST
            }
            RolloutStage::SwarmUpdating { version, force_update } => {
                self.set_swarm_before(Previous { version, force_update });
                Self::SWARM_UPDATING
            }
        });
    }

    fn set_swarm_before(&self, before: Previous) {
        *self.swarm_before.lock().unwrap_or_else(PoisonError::into_inner) = Some(before);
    }

    /// The Swarm service as it was before a host's release task touched it, if one got that far.
    pub(crate) fn swarm_before(&self) -> Option<Previous> {
        *self.swarm_before.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Recorded before a task is handed to a host, which would outlive this deployment.
    pub(super) fn keep_host_task(&self, link: &ServerExecutor, command_id: Option<String>) {
        let task = command_id.map(|command_id| (link.clone(), command_id));
        *self.host_task.lock().unwrap_or_else(PoisonError::into_inner) = task;
    }

    /// Makes sure no host is still changing containers, and learns how far it got. `Err` when that
    /// cannot be known, so that nothing is undone under a task that may still be running.
    pub(crate) async fn stop_host_task(&self) -> Result<(), String> {
        let task = self.host_task.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some((link, command_id)) = task else {
            return Ok(());
        };
        bounded(rollout_task::stop(&link, &command_id, self)).await?;
        if let Some(service) = self.service_id {
            rollout_task::forget_host_task(service, &link).await;
        }
        Ok(())
    }

    fn set(&self, stage: u8) {
        self.stage.store(stage, Ordering::SeqCst);
    }

    pub(crate) fn mark(&self, stage: u8) {
        self.set(stage);
    }

    pub(crate) fn stage(&self) -> u8 {
        self.stage.load(Ordering::SeqCst)
    }

    pub(super) fn set_compose(&self, undo: Option<ComposeUndo>) {
        *self.compose.lock().unwrap_or_else(PoisonError::into_inner) = undo.map(Arc::new);
    }

    pub(super) fn compose(&self) -> Option<Arc<ComposeUndo>> {
        self.compose.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Recorded before the key is written, so that a cancelled write is still cleaned up.
    pub(super) fn keep_key(&self, executor: &CommandExecutor, path: &str) {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        keys.push((executor.clone(), path.to_string()));
    }

    /// For keys the host has already removed itself.
    pub(super) fn forget_keys(&self) {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// Deletes this deployment's keys from their hosts, and says which could not be.
    pub(crate) async fn remove_keys(&self) -> Vec<String> {
        let keys = std::mem::take(&mut *self.keys.lock().unwrap_or_else(PoisonError::into_inner));
        let mut failures = Vec::new();
        for (executor, path) in keys {
            let removed = bounded(async {
                let cli = OsCli::new(&executor);
                let delete = cli.file_api().file(path.as_str()).delete();
                delete.run().await.map(drop).map_err(|e| e.to_string())
            })
            .await;
            if let Err(error) = removed {
                failures.push(format!("The deploy key {path} was left on the server: {error}"));
            }
        }
        failures
    }
}

pub(super) async fn bounded<T>(work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    host_tasks::bounded(laravel::config().section::<Timeouts>().restore(), work).await
}

async fn container_exists(docker: &DockerCli, name: &str) -> Result<bool, String> {
    let out = docker
        .containers()
        .ps()
        .all()
        .filter(ContainerFilter::name(format!("^/{name}$")))
        .format("{{.Names}}")
        .run()
        .await
        .map_err(|e| format!("docker ps failed: {e}"))?;
    Ok(out.stdout.lines().any(|line| line.trim() == name))
}

/// Undoes a rollout that was cancelled or ran out of time, and says what it did.
pub(crate) async fn abandon_rollout(
    docker: &DockerCli,
    name: &str,
    swap: &Swap,
) -> Result<Option<&'static str>, String> {
    match swap.stage() {
        Swap::TRIAL => {
            bounded(async {
                docker
                    .container(trial_name(name))
                    .remove()
                    .force()
                    .run()
                    .await
                    .map_err(|e| format!("removing the new container failed: {e}"))?;
                Ok(Some("Removed the new container; the previous one was not touched"))
            })
            .await
        }
        Swap::REPLACING => {
            let limit = laravel::config().section::<Timeouts>().restore();
            if !restore_previous(docker, name, limit).await? {
                // Stopped or renamed back already, but maybe not started yet...
                bounded(start_previous(docker, name)).await?;
            }
            Ok(Some("Restored the previous container"))
        }
        Swap::FIRST => {
            bounded(async {
                if !container_exists(docker, name).await? {
                    return Ok(None);
                }
                docker
                    .container(name)
                    .remove()
                    .force()
                    .run()
                    .await
                    .map_err(|e| format!("removing the new container failed: {e}"))?;
                Ok(Some("Removed the new container"))
            })
            .await
        }
        _ => Ok(None),
    }
}

/// [`abandon_rollout`] for a plan running on Swarm.
pub(crate) async fn abandon_swarm(
    docker: &DockerCli,
    plan: &super::plan::SwarmPlan,
    swap: &Swap,
) -> Result<Option<&'static str>, String> {
    super::swarm::rollout::abandon(docker, &plan.stack, &plan.service, swap).await
}
