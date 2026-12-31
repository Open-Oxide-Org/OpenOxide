//! Copying a volume with its users stopped, and dumping a database, each as one task.

use std::time::Duration;

use os::docker::DockerCli;
use os::docker::query::filter::{ContainerFilter, ContainerStatus};
use os::exec::CommandExecutor;
use platform::utils::backup::database::{DatabaseDumper, Scratch};
use platform::utils::backup::retention;
use platform::utils::backup::volume::{VolumeBackupRunner, VolumeSource};
use tokio_util::sync::CancellationToken;

use crate::prelude::*;
use crate::services::backups::{prepare_volume, standalone};
use crate::tasks::backups::{
    BackupStore, DatabaseDumpReport, LogicalDump, StoppedWorkload, TRANSFER_LIMIT, TransferDirection,
    VolumeTransferReport, VolumeUsers,
};

const SWARM_SERVICE_LABEL: &str = "com.docker.swarm.service.name";
const TASK_STOP_CHECKS: u32 = 60;
const TASK_STOP_INTERVAL: Duration = Duration::from_secs(1);

/// The Swarm service a container is a task of, from `docker ps`'s `key=value,…` label list.
pub fn swarm_service(labels: &str) -> Option<&str> {
    labels
        .split(',')
        .find_map(|label| label.strip_prefix(SWARM_SERVICE_LABEL)?.strip_prefix('='))
}

/// The replicas to scale `service` back to once it has been stopped.
pub async fn swarm_replicas(control: &DockerCli, service: &str) -> Result<u32, String> {
    let inspected = control.services().inspect(service).await.map_err(|e| e.to_string())?;
    inspected
        .spec
        .mode
        .get("Replicated")
        .and_then(|mode| mode["Replicas"].as_u64())
        .and_then(|replicas| u32::try_from(replicas).ok())
        .ok_or_else(|| format!("Swarm service {service} is not replicated, so it cannot be scaled to zero."))
}

/// Scales `service` to zero and waits for its tasks on the data host to exit.
pub async fn scale_to_zero(control: &DockerCli, data: &DockerCli, service: &str) -> Result<(), String> {
    control
        .services()
        .scale()
        .detach()
        .service(service, 0)
        .run()
        .await
        .map_err(|e| e.to_string())?;

    for _ in 0..TASK_STOP_CHECKS {
        let running = data
            .containers()
            .ps()
            .filter(ContainerFilter::Status(ContainerStatus::Running))
            .filter(ContainerFilter::Label(SWARM_SERVICE_LABEL.into(), service.into()))
            .list()
            .await
            .map_err(|e| e.to_string())?;
        if running.is_empty() {
            return Ok(());
        }
        tokio::time::sleep(TASK_STOP_INTERVAL).await;
    }
    Err(format!("Swarm service {service} did not stop in time."))
}

/// Brings back everything a transfer stopped; the last failure is returned after trying them all.
pub async fn start_again(control: &DockerCli, data: &DockerCli, stopped: Vec<StoppedWorkload>) -> Result<(), String> {
    let mut result = Ok(());
    for item in stopped {
        match item {
            StoppedWorkload::Container(id) => {
                if let Err(e) = data.container(&id).start().run().await {
                    result = Err(format!("Could not restart container {id}: {e}"));
                }
            }
            StoppedWorkload::Service { name, replicas } => {
                if let Err(e) = control.services().scale().detach().service(&name, replicas).run().await {
                    result = Err(format!("Could not scale service {name} back to {replicas}: {e}"));
                }
            }
        }
    }
    result
}

/// Keeps the `keep_latest` newest backups beside `object_key`. A failure is a warning, as the new
/// backup is already stored.
async fn prune(
    executor: &CommandExecutor,
    store: &BackupStore,
    object_key: &str,
    keep_latest: usize,
) -> Option<String> {
    let (directory, _) = object_key.rsplit_once('/')?;
    emit::step("Removing old backups");
    retention::prune(executor, &store.0, directory, object_key, keep_latest)
        .await
        .err()
        .map(|error| format!("Old backups were not pruned: {error}"))
}

/// Stops what uses the volume, reporting each one before it is touched so the caller can bring it
/// back if this task never finishes.
async fn stop_users(
    docker: &DockerCli,
    users: VolumeUsers,
    volume: &str,
    stopped: &mut Vec<StoppedWorkload>,
) -> Result<(), String> {
    let filter = match users {
        VolumeUsers::Volume(name) => ContainerFilter::volume(name),
        VolumeUsers::Label(name, value) => ContainerFilter::Label(name, value),
    };
    let containers = docker
        .containers()
        .ps()
        .filter(ContainerFilter::Status(ContainerStatus::Running))
        .filter(filter)
        .list()
        .await
        .map_err(|e| format!("Could not list containers using {volume}: {e}"))?;

    let failed = |e: String| format!("Could not stop a container using {volume}: {e}");
    for container in containers {
        match swarm_service(&container.labels) {
            Some(service) => {
                let known = stopped
                    .iter()
                    .any(|item| matches!(item, StoppedWorkload::Service { name, .. } if name == service));
                if known {
                    continue;
                }
                let replicas = swarm_replicas(docker, service).await.map_err(failed)?;
                // Recorded before scaling, so a partly applied scale is undone too.
                let item = StoppedWorkload::Service {
                    name: service.to_string(),
                    replicas,
                };
                stopped.push(item.clone());
                emit::stopping(item).await;
                scale_to_zero(docker, docker, service).await.map_err(failed)?;
            }
            None => {
                let item = StoppedWorkload::Container(container.id.clone());
                stopped.push(item.clone());
                emit::stopping(item).await;
                docker
                    .container(&container.id)
                    .stop()
                    .run()
                    .await
                    .map_err(|e| failed(e.to_string()))?;
            }
        }
    }
    Ok(())
}

async fn copy(
    source: VolumeSource,
    direction: TransferDirection,
    store: &BackupStore,
    object_key: &str,
) -> Result<(), String> {
    let executor = ctx::executor();
    let backup = standalone(source);
    let runner = VolumeBackupRunner::new(&executor, &backup, &store.0);
    let cancel = CancellationToken::new();
    let done = match direction {
        TransferDirection::Upload => {
            emit::step(format!("Uploading {object_key}"));
            tokio::time::timeout(TRANSFER_LIMIT, runner.run(object_key, &cancel))
                .await
                .map(|done| done.map(drop).map_err(|e| format!("Backup failed: {e}")))
        }
        TransferDirection::Download => {
            emit::step(format!("Restoring {object_key}"));
            tokio::time::timeout(TRANSFER_LIMIT, runner.run_restore(object_key, &cancel))
                .await
                .map(|done| done.map(drop).map_err(|e| format!("Restore failed: {e}")))
        }
    };
    done.unwrap_or_else(|_| Err("The transfer did not finish in time.".to_string()))
}

/// Stop, copy, start again, then retention. What was stopped is started again however the copy went.
pub(crate) async fn volume(
    source: VolumeSource,
    direction: TransferDirection,
    users: Option<VolumeUsers>,
    store: BackupStore,
    object_key: String,
    keep_latest: Option<usize>,
) -> Result<VolumeTransferReport, String> {
    prepare_volume(source.clone()).await?;
    let docker = ctx::docker();
    let volume = match &source {
        VolumeSource::Volume(name) | VolumeSource::Directory(name) => name.clone(),
    };

    let mut stopped = Vec::new();
    let mut result = match users {
        Some(users) => stop_users(&docker, users, &volume, &mut stopped).await,
        None => Ok(()),
    };
    if result.is_ok() {
        result = copy(source, direction, &store, &object_key).await;
    }
    if !stopped.is_empty() {
        emit::step("Starting what was stopped");
    }
    let mut left_stopped = false;
    if let Err(error) = start_again(&docker, &docker, stopped).await {
        left_stopped = true;
        result = Err(error);
    }

    let warning = match (&result, keep_latest) {
        (Ok(()), Some(keep)) => prune(&ctx::executor(), &store, &object_key, keep).await,
        _ => None,
    };
    Ok(VolumeTransferReport {
        error: result.err(),
        left_stopped,
        warning,
    })
}

/// Where a Postgres image mounts `host_dir`, which its image decides.
async fn data_mount(docker: &DockerCli, dumper: &DatabaseDumper, host_dir: &str) -> Option<String> {
    for filter in dumper.container_filters() {
        let running = docker
            .containers()
            .ps()
            .filter(ContainerFilter::Status(ContainerStatus::Running))
            .filter(filter)
            .list()
            .await
            .ok()?;
        if let Some(container) = running.first() {
            let inspected = docker.containers().inspect(&container.id).await.ok()?;
            let mount = inspected.mounts.into_iter().find(|mount| mount.source == host_dir)?;
            return Some(mount.destination.trim_end_matches('/').to_string());
        }
    }
    None
}

async fn located(docker: &DockerCli, dumper: &DatabaseDumper, mut scratch: Scratch) -> Scratch {
    if matches!(dumper, DatabaseDumper::Postgres { .. })
        && let Some(mounted) = data_mount(docker, dumper, &scratch.host_dir).await
    {
        scratch.container_dir = mounted;
    }
    scratch
}

/// Finds where the dump can be staged, streams it to the store, then applies retention.
pub(crate) async fn database(
    mut dump: LogicalDump,
    store: BackupStore,
    object_key: String,
    keep_latest: usize,
) -> Result<DatabaseDumpReport, String> {
    let executor = ctx::executor();
    if let Some(scratch) = dump.scratch.take() {
        dump.scratch = Some(located(&ctx::docker(), &dump.dumper, scratch).await);
    }
    emit::step(format!("Dumping to {object_key}"));
    let cancel = CancellationToken::new();
    let runner = dump.runner(&executor, &store.0);
    match tokio::time::timeout(TRANSFER_LIMIT, runner.run(&object_key, &cancel)).await {
        Ok(done) => done.map(drop).map_err(|e| format!("Backup failed: {e}"))?,
        Err(_) => {
            let _ = retention::delete(&executor, &store.0, &object_key).await;
            return Err("The dump did not finish in time.".to_string());
        }
    }
    Ok(DatabaseDumpReport {
        warning: prune(&executor, &store, &object_key, keep_latest).await,
    })
}
