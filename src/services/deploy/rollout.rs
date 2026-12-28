use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::docker::core::{Mount, Port};
use os::docker::handles::RestartPolicy;
use os::docker::query::filter::ContainerFilter;
use os::exec::{CommandExecutor, ExecError};
use os::git::types::GitAuth;
use tokio_util::sync::CancellationToken;

use super::compose_restore::ComposeUndo;
use super::error::{DeployError, is_transient};
use super::health_wait::{HEALTHCHECK_FORMAT, ready_limit};
use super::patches::{self, PatchPath};
use super::plan::ContainerPlan;
use super::retry;
use super::stream::follow_until_idle;
use crate::config::timeouts::Timeouts;
use crate::jobs::deploy_log::DeployLog;

/// A server that stops sending mid-clone fails the deployment after this long, not at its 30 minute deadline.
const FETCH_IDLE_LIMIT: Duration = Duration::from_secs(180);
const READY_POLL: Duration = Duration::from_secs(2);
/// Consecutive good polls before a container without a `HEALTHCHECK` counts as up.
const STABLE_POLLS: u32 = 3;
pub(super) const STARTUP_LOG_LINES: usize = 30;
const FAILURE_LOG_LINES: usize = 100;
const INSPECT_FORMAT: &str = "{{.State.Status}}|{{.RestartCount}}|{{if .State.Health}}{{.State.Health.Status}}{{end}}";

#[derive(Debug, PartialEq, Eq)]
pub enum Readiness {
    Healthy,
    /// Up, but with no health check to confirm it.
    Running,
    Starting,
    Failed(String),
}

/// Reads one `docker inspect` line in [`INSPECT_FORMAT`].
pub fn readiness(inspect: &str) -> Readiness {
    let mut fields = inspect.trim().split('|');
    let status = fields.next().unwrap_or_default();
    let restarts: u32 = fields.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    let health = fields.next().unwrap_or_default();

    if matches!(status, "exited" | "dead" | "restarting") || restarts > 0 || health == "unhealthy" {
        return Readiness::Failed(format!("status {status}, {restarts} restarts, health {health:?}"));
    }
    match (status, health) {
        ("running", "healthy") => Readiness::Healthy,
        ("running", "") => Readiness::Running,
        _ => Readiness::Starting,
    }
}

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

fn previous_name(name: &str) -> String {
    format!("{name}-previous")
}

/// The replaced container on its way out, which is never restored.
fn retired_name(name: &str) -> String {
    format!("{name}-retired")
}

/// What a rollout in progress has changed on the host, so an abandoned one can be undone.
#[derive(Default)]
pub(crate) struct Swap {
    stage: AtomicU8,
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

/// Puts back the container an unfinished rollout set aside; `false` when there is none.
async fn restore_previous(docker: &DockerCli, name: &str) -> Result<bool, String> {
    bounded(async {
        let previous = previous_name(name);
        if !container_exists(docker, &previous).await? {
            return Ok(false);
        }
        // There may be no candidate to remove.
        let _ = docker.container(name).remove().force().run().await;
        docker
            .containers()
            .rename(&previous, name)
            .run()
            .await
            .map_err(|e| format!("restoring the previous container failed: {e}"))?;
        start_previous(docker, name).await?;
        Ok(true)
    })
    .await
}

async fn start_previous(docker: &DockerCli, name: &str) -> Result<(), String> {
    docker
        .container(name)
        .start()
        .run()
        .await
        .map_err(|e| format!("restarting the previous container failed: {e}"))?;
    Ok(())
}

pub(super) async fn bounded<T>(work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    let limit = laravel::config().section::<Timeouts>().restore();
    tokio::time::timeout(limit, work)
        .await
        .unwrap_or_else(|_| Err(format!("restoring timed out after {}s", limit.as_secs())))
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
            if !restore_previous(docker, name).await? {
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

async fn wait_until_ready(docker: &DockerCli, name: &str, log: &mut DeployLog) -> Result<(), String> {
    let mut stable = 0;
    let mut reported = None;
    let mut limit = None;
    let containers = docker.containers();
    let mut attempt = 0_u32;
    loop {
        let out = retry::transient(|| containers.inspect_cmd(name).format(INSPECT_FORMAT).run())
            .await
            .map_err(DeployError::Inspect)?;
        let state = readiness(&out.stdout);
        let progress = match &state {
            Readiness::Healthy => "Health check passed",
            Readiness::Running => "Container is running, no health check; confirming it stays up",
            Readiness::Starting => "Container is starting, waiting for its health check",
            Readiness::Failed(_) => "Container stopped or became unhealthy",
        };
        if reported != Some(progress) {
            log.step(format!("{progress} ({}s)", u64::from(attempt) * READY_POLL.as_secs()))
                .await;
            reported = Some(progress);
        }
        match &state {
            Readiness::Healthy => return Ok(()),
            Readiness::Running => stable += 1,
            Readiness::Starting => stable = 0,
            Readiness::Failed(reason) => return Err(format!("Container failed to start: {reason}")),
        }
        if stable >= STABLE_POLLS {
            return Ok(());
        }
        // Asked only of a container still starting, which may have a slow healthcheck.
        if state == Readiness::Starting && limit.is_none() {
            let check = containers.inspect_cmd(name).format(HEALTHCHECK_FORMAT).run().await;
            limit = check.ok().map(|check| ready_limit(check.stdout.trim()));
        }
        attempt += 1;
        if u64::from(attempt) * READY_POLL.as_secs() >= limit.unwrap_or_else(|| ready_limit("")).as_secs() {
            return Err("Container did not become ready in time.".to_string());
        }
        tokio::time::sleep(READY_POLL).await;
    }
}

/// The container is removed after a failed rollout, so its output has to be read first.
async fn append_container_logs(docker: &DockerCli, name: &str, lines: usize, log: &mut DeployLog) {
    match docker.container(name).logs().tail(lines).output().await {
        Ok(output) => {
            log.step(format!("Container logs (last {lines} lines)")).await;
            log.output(&output);
        }
        Err(error) => log.step(format!("Could not read container logs: {error}")).await,
    }
}

fn trial_name(name: &str) -> String {
    format!("{name}-candidate")
}

/// Runs the new release beside the live container until it is ready. It takes no host ports, which
/// the live one holds, and none of the custom labels, which could route traffic to it.
async fn try_candidate(
    docker: &DockerCli,
    plan: &ContainerPlan,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let name = trial_name(&plan.name);
    // There is usually no leftover to remove.
    let _ = docker.container(&name).remove().force().run().await;
    swap.set(Swap::TRIAL);
    log.step(format!(
        "Checking the new release in {name}; {} keeps running meanwhile",
        plan.name
    ))
    .await;
    let result = start_candidate(docker, plan, &name, true, log).await;
    let _ = docker.container(&name).remove().force().run().await;
    swap.set(Swap::IDLE);

    result.map_err(|error| format!("{error}\nThe previous container was not touched."))
}

async fn start_candidate(
    docker: &DockerCli,
    plan: &ContainerPlan,
    name: &str,
    trial: bool,
    log: &mut DeployLog,
) -> Result<(), String> {
    let containers = docker.containers();
    let mut create = containers
        .create(&plan.image)
        .name(name)
        .detach()
        .restart(match trial {
            true => RestartPolicy::No,
            false => plan.options.restart.clone().unwrap_or(RestartPolicy::UnlessStopped),
        })
        .label("openoxide.service_id", plan.service_id.to_string())
        .envs(plan.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    if let Some(publish) = plan.publish.as_ref().filter(|_| !trial) {
        let mut port = Port::tcp(publish.host, publish.container);
        if let Some(ip) = publish.host_ip {
            port = port.host_ip(ip);
        }
        create = create.publish(port);
    }
    if let Some(network) = plan.network {
        create = create.network(network);
    }
    if let Some((source, target)) = &plan.mount {
        create = create.mount(Mount::bind(source, target));
    }
    if let Some(memory) = plan.memory {
        create = create.memory(memory);
    }
    if let Some(cpus) = plan.cpus {
        create = create.cpus(cpus);
    }
    let options = &plan.options;
    for port in options.ports.iter().filter(|_| !trial) {
        create = create.publish(port.clone());
    }
    for mount in &options.mounts {
        create = create.mount(mount.clone());
    }
    for (key, value) in options.labels.iter().filter(|_| !trial) {
        create = create.label(key, value);
    }
    if let Some(seconds) = options.stop_timeout {
        create = create.stop_timeout(seconds);
    }
    if let Some(driver) = &options.log_driver {
        create = create.log_driver(driver);
    }
    if let Some(check) = &options.healthcheck {
        create = create
            .health_cmd(&check.command)
            .health_interval(check.interval)
            .health_timeout(check.timeout)
            .health_retries(check.retries);
    }
    if let Some(memory) = options.memory_reservation {
        create = create.memory_reservation(memory);
    }
    if let Some(entrypoint) = plan.entrypoint {
        create = create.entrypoint([entrypoint]);
    }
    if !plan.command.is_empty() {
        create = create.command(plan.command.clone());
    }
    log.step(format!(
        "Starting container {} from {} with {} environment variables",
        name,
        plan.image,
        plan.env.len()
    ))
    .await;
    let out = create
        .run()
        .await
        .map_err(|error| run_error(&error.to_string(), plan.publish.as_ref().map(|publish| publish.host)))?;
    log.output(&out.stderr);
    let id: String = out.stdout.trim().chars().take(12).collect();
    if !id.is_empty() {
        log.output(&format!("Container ID: {id}"));
    }

    // Docker refuses to join a network twice, and `--network` already joined this one.
    for network in plan
        .options
        .networks
        .iter()
        .filter(|network| Some(network.as_str()) != plan.network)
    {
        docker
            .networks()
            .connect(network, name)
            .run()
            .await
            .map_err(|e| format!("joining network {network} failed: {e}"))?;
    }

    let ready = wait_until_ready(docker, name, log).await;
    let lines = if ready.is_ok() {
        STARTUP_LOG_LINES
    } else {
        FAILURE_LOG_LINES
    };
    append_container_logs(docker, name, lines, log).await;
    ready
}

fn run_error(error: &str, port: Option<u16>) -> String {
    let taken = error.contains("port is already allocated") || error.contains("address already in use");
    match taken {
        true => {
            let current = port.map(|port| format!(" (currently {port})")).unwrap_or_default();
            format!(
                "A host port is already in use on this server. Change the service's published port{current}, then \
                 deploy again.\ndocker run failed: {error}"
            )
        }
        false => format!("docker run failed: {error}"),
    }
}

/// Deletes the replaced container. It is renamed first, so that a failed delete cannot make the
/// next rollout mistake it for an unfinished one and bring the old release back.
async fn retire(docker: &DockerCli, previous: &str, retired: &str, swap: &Swap, log: &mut DeployLog) {
    let renamed = docker.containers().rename(previous, retired).run().await;
    let target = if renamed.is_ok() { retired } else { previous };
    // The new release is the one to keep from here on, even if this deployment is cancelled.
    swap.set(Swap::IDLE);
    if let Err(error) = docker.container(target).remove().force().run().await {
        log.step(format!(
            "Warning: the replaced container {target} could not be removed: {error}"
        ))
        .await;
    }
}

/// Swaps the running container for the planned one, keeping the old one until the new one is ready.
/// A stateless release is first proven beside the live container, so a broken one causes no outage.
/// `swap` records how far it got, for [`abandon_rollout`].
pub(super) async fn roll_out(
    docker: &DockerCli,
    plan: &ContainerPlan,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let name = &plan.name;
    let previous = previous_name(name);
    let retired = retired_name(name);
    // Usually absent; it is deleted here when the last rollout could not.
    let _ = docker.container(&retired).remove().force().run().await;
    restore_previous(docker, name).await?;
    let replacing = container_exists(docker, name).await?;

    let stateless = plan.mount.is_none() && !plan.options.stateful;
    if replacing && stateless {
        try_candidate(docker, plan, swap, log).await?;
    }

    swap.set(if replacing { Swap::REPLACING } else { Swap::FIRST });
    let result = async {
        if replacing {
            log.step(format!(
                "Stopping the current container {name} (kept until the new one is up)"
            ))
            .await;
            docker
                .containers()
                .rename(name, &previous)
                .run()
                .await
                .map_err(|e| format!("docker rename failed: {e}"))?;
            docker
                .container(&previous)
                .stop()
                .run()
                .await
                .map_err(|e| format!("docker stop failed: {e}"))?;
        }
        start_candidate(docker, plan, name, false, log).await
    }
    .await;

    match &result {
        Ok(_) if replacing => retire(docker, &previous, &retired, swap, log).await,
        Ok(_) => {}
        Err(error) if replacing => {
            log.step("Restoring the previous container").await;
            restore_previous(docker, name)
                .await
                .map_err(|restore| format!("{error}\n{restore}"))?;
        }
        Err(_) => {
            let _ = docker.container(name).remove().force().run().await;
        }
    }
    swap.set(Swap::IDLE);

    result
}
