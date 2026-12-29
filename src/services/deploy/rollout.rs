use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::docker::query::filter::ContainerFilter;
use os::exec::{CommandExecutor, ExecError};
use os::git::types::GitAuth;
use tokio_util::sync::CancellationToken;

use super::compose_restore::ComposeUndo;
use super::patches::{self, PatchPath};
use super::rollout_task;
use super::stream::follow_until_idle;
use crate::config::timeouts::Timeouts;
use crate::jobs::deploy_log::DeployLog;
use crate::services::server::executor::ServerExecutor;
use host_tasks::{DeployError, RolloutStage, is_transient, restore_previous, retry, start_previous, trial_name};

/// A server that stops sending mid-clone fails the deployment after this long, not at its 30 minute deadline.
const FETCH_IDLE_LIMIT: Duration = Duration::from_secs(180);

/// Brings `dir` to the tip of `branch`. `keep_replaced` moves a directory that is not yet a
/// checkout aside instead of deleting it, as a compose stack may keep data under it.
#[allow(clippy::too_many_arguments)]
pub(super) async fn sync_repository(
    cli: &OsCli<'_>,
    dir: &str,
    repo_url: &str,
    branch: &str,
    submodules: bool,
    auth: Option<&GitAuth>,
    keep_replaced: bool,
    written_before: &[PatchPath],
    log: &mut DeployLog,
) -> Result<(), String> {
    let git = cli.git();
    let cancel = CancellationToken::new();
    let has_clone = directory_exists(cli, &format!("{dir}/.git")).await?;

    if !has_clone {
        // Cloned beside the directory, which may hold an uploaded archive or half a clone.
        let staging = format!("{dir}.clone");
        delete_directory(cli, &staging).await?;
        let mut clone = git.clone(repo_url).branch(branch).destination(&staging).progress();
        if let Some(auth) = auth {
            clone = clone.auth(auth.clone());
        }
        let cloned = Box::pin(follow_until_idle(log, FETCH_IDLE_LIMIT, |sender| {
            clone.stream_cancelled(sender, &cancel)
        }))
        .await;
        if let Err(error) = cloned {
            // The clone's own error is the one worth reporting.
            let _ = delete_directory(cli, &staging).await;
            return Err(format!("git clone failed: {error}"));
        }
        move_into_place(cli, &staging, dir, keep_replaced, log).await?;
        return update_submodules(&git, dir, submodules, auth, log).await;
    }

    // Fetching by URL follows a changed remote, and a forced checkout follows a force-push.
    let repository = Clone::clone(&git).with_repository(dir);
    let mut delays = retry::delays();
    loop {
        let mut fetch = repository
            .fetch()
            .end_of_options()
            .remote(repo_url)
            .refspec(branch)
            .progress();
        if let Some(auth) = auth {
            fetch = fetch.auth(auth.clone());
        }
        let fetched = Box::pin(follow_until_idle(log, FETCH_IDLE_LIMIT, |sender| {
            fetch.stream_cancelled(sender, &cancel)
        }))
        .await;
        match fetched {
            Ok(()) => break,
            Err(error) => match delays.next().filter(|_| is_transient(&error)) {
                Some(delay) => {
                    log.step("Fetch was interrupted; trying again").await;
                    tokio::time::sleep(delay).await;
                }
                None => return Err(DeployError::Fetch(error).into()),
            },
        }
    }
    // Only now that the fetch worked, so a failed one leaves the patched files alone.
    patches::clear(cli, dir, written_before, log).await?;
    let out = repository
        .checkout()
        .force()
        .create_or_reset(branch)
        .start_point("FETCH_HEAD")
        .run()
        .await
        .map_err(|e| format!("git checkout failed: {e}"))?;

    log.output(&out.stdout);
    log.output(&out.stderr);
    update_submodules(&git, dir, submodules, auth, log).await
}

async fn directory_exists(cli: &OsCli<'_>, dir: &str) -> Result<bool, String> {
    match cli.dir_api().dir(dir).exists().run().await {
        Ok(_) => Ok(true),
        Err(ExecError::CommandFailed { code: Some(1), .. }) => Ok(false),
        Err(error) => Err(format!("Could not inspect {dir}: {error}")),
    }
}

async fn delete_directory(cli: &OsCli<'_>, dir: &str) -> Result<(), String> {
    cli.dir_api()
        .dir(dir)
        .delete()
        .run()
        .await
        .map(drop)
        .map_err(|e| format!("Clearing {dir} failed: {e}"))
}

async fn move_into_place(
    cli: &OsCli<'_>,
    staging: &str,
    dir: &str,
    keep_replaced: bool,
    log: &mut DeployLog,
) -> Result<(), String> {
    let moved = |from: String, to: String| async move {
        cli.file_api()
            .file(from.as_str())
            .move_to(to.as_str())
            .force()
            .execute()
            .await
            .map(drop)
            .map_err(|e| format!("Moving {from} to {to} failed: {e}"))
    };
    if directory_exists(cli, dir).await? {
        if keep_replaced {
            // Succeeds, leaving nothing to move aside, only when the directory is empty.
            let _ = cli.dir_api().dir(dir).remove_if_empty().run().await;
            if directory_exists(cli, dir).await? {
                let aside = format!("{dir}.replaced-{}", uuid::Uuid::new_v4().simple());
                log.step(format!("{dir} was not a Git checkout; it was moved to {aside}"))
                    .await;
                moved(dir.to_string(), aside).await?;
            }
        } else {
            delete_directory(cli, dir).await?;
        }
    }
    moved(staging.to_string(), dir.to_string()).await
}

/// Checks `commit` out as `branch`, with the submodules that commit records.
#[allow(clippy::too_many_arguments)]
pub(super) async fn checkout_commit(
    cli: &OsCli<'_>,
    dir: &str,
    branch: &str,
    commit: &str,
    submodules: bool,
    auth: Option<&GitAuth>,
    log: &mut DeployLog,
) -> Result<(), String> {
    let git = cli.git();
    Clone::clone(&git)
        .with_repository(dir)
        .checkout()
        .force()
        .create_or_reset(branch)
        .start_point(commit)
        .run()
        .await
        .map_err(|e| format!("git checkout failed: {e}"))?;
    update_submodules(&git, dir, submodules, auth, log).await
}

/// A checkout leaves submodule directories empty (or at an old commit) until they are updated.
async fn update_submodules(
    git: &os::git::GitCli,
    dir: &str,
    enabled: bool,
    auth: Option<&GitAuth>,
    log: &mut DeployLog,
) -> Result<(), String> {
    if !enabled {
        return Ok(());
    }
    let repository = Clone::clone(git).with_repository(dir);
    let mut update = repository.submodule().update().init().recursive();
    if let Some(auth) = auth {
        update = update.auth(auth.clone());
    }
    let out = update
        .run()
        .await
        .map_err(|e| format!("git submodule update failed: {e}"))?;
    log.output(&out.stdout);
    log.output(&out.stderr);
    Ok(())
}

/// What a rollout in progress has changed on the host, so an abandoned one can be undone.
#[derive(Default)]
pub(crate) struct Swap {
    stage: AtomicU8,
    host_task: Mutex<Option<(ServerExecutor, String)>>,
    /// Deploy keys written to hosts, with the executor that wrote each.
    keys: Mutex<Vec<(CommandExecutor, String)>>,
    compose: Mutex<Option<Arc<ComposeUndo>>>,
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

    pub(super) fn mark_rollout(&self, stage: RolloutStage) {
        self.set(match stage {
            RolloutStage::Idle => Self::IDLE,
            RolloutStage::Trial => Self::TRIAL,
            RolloutStage::Replacing => Self::REPLACING,
            RolloutStage::First => Self::FIRST,
        });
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
        bounded(rollout_task::stop(&link, &command_id, self)).await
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
