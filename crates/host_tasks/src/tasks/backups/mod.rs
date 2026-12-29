//! The data-moving steps of a service backup or restore, run beside the data. Which containers to
//! stop, and what to record, stays with the panel.
//!
//! Credentials travel only inside the task's request, which is never stored.

use std::fmt;
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::exec::CommandExecutor;
use platform::utils::backup::database::{BackupRunner, DatabaseDumper, S3Destination, Scratch};
use platform::utils::backup::retention::{self, StoredObject};
use platform::utils::backup::volume::{VolumeBackup, VolumeBackupRunner, VolumeServiceTarget, VolumeSource};
use platform::utils::setup::HostTool;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::{ctx, host_task};

/// Shorter than the job timeout, so containers stopped for a transfer are always started again.
const TRANSFER_LIMIT: Duration = Duration::from_secs(25 * 60);

/// Where backups are kept, with the keys to it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BackupStore(pub S3Destination);

impl fmt::Debug for BackupStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// How one running database is dumped and loaded.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct LogicalDump {
    pub dumper: DatabaseDumper,
    /// Where the dump waits when nothing can pipe it.
    pub scratch: Option<Scratch>,
    /// The compose project and service of a database inside a stack.
    pub compose: Option<(String, String)>,
}

impl fmt::Debug for LogicalDump {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl LogicalDump {
    fn runner<'a>(&'a self, executor: &'a CommandExecutor, store: &'a S3Destination) -> BackupRunner<'a> {
        let mut runner = BackupRunner::new(executor, &self.dumper, store);
        if let Some(scratch) = &self.scratch {
            runner = runner.staged_through(scratch.clone());
        }
        if let Some((project, service)) = &self.compose {
            runner = runner.in_compose(project, service);
        }
        runner
    }
}

/// Streams a live dump of the database to the store. A failed dump leaves no object behind.
#[host_task]
pub async fn upload_database_dump(dump: LogicalDump, store: BackupStore, object_key: String) -> Result<(), String> {
    let executor = ctx::executor();
    let cancel = CancellationToken::new();
    let runner = dump.runner(&executor, &store.0);
    match tokio::time::timeout(TRANSFER_LIMIT, runner.run(&object_key, &cancel)).await {
        Ok(done) => done.map(drop).map_err(|e| format!("Backup failed: {e}")),
        Err(_) => {
            let _ = retention::delete(&executor, &store.0, &object_key).await;
            Err("The dump did not finish in time.".to_string())
        }
    }
}

#[host_task]
pub async fn load_database_dump(dump: LogicalDump, store: BackupStore, object_key: String) -> Result<(), String> {
    let executor = ctx::executor();
    let cancel = CancellationToken::new();
    let runner = dump.runner(&executor, &store.0);
    match tokio::time::timeout(TRANSFER_LIMIT, runner.run_restore(&object_key, &cancel)).await {
        Ok(done) => done.map(drop).map_err(|e| format!("Restore failed: {e}")),
        Err(_) => Err("The restore did not finish in time.".to_string()),
    }
}

/// Makes sure rclone is there and the volume to copy exists, before anything is stopped for it.
#[host_task]
pub async fn prepare_volume_transfer(source: VolumeSource) -> Result<(), String> {
    let executor = ctx::executor();
    let cli = OsCli::new(&executor);
    // The agent host has no shell here; its transport installs rclone when the host lacks it.
    let available = match &executor {
        CommandExecutor::Agent(_) => executor.run("rclone", ["version"]).await.map(|out| out.success()),
        _ => HostTool::Rclone.ensure(&executor).await.map(|()| true),
    };
    if !matches!(available, Ok(true)) {
        return Err(
            "rclone is not available on this server and could not be installed. Run server setup again.".to_string(),
        );
    }
    // Mounting a missing source would create an empty one and report an empty backup as a success.
    let docker: DockerCli = cli.docker();
    match &source {
        VolumeSource::Volume(name) => docker
            .volume(name)
            .inspect_raw()
            .await
            .map(drop)
            .map_err(|e| format!("Docker volume {name} was not found: {e}")),
        VolumeSource::Directory(path) => cli
            .dir_api()
            .dir(path.as_str())
            .exists()
            .run()
            .await
            .map(drop)
            .map_err(|e| format!("Database directory {path} was not found: {e}")),
    }
}

#[host_task]
pub async fn upload_volume(source: VolumeSource, store: BackupStore, object_key: String) -> Result<(), String> {
    let executor = ctx::executor();
    let backup = standalone(source);
    let runner = VolumeBackupRunner::new(&executor, &backup, &store.0);
    let cancel = CancellationToken::new();
    match tokio::time::timeout(TRANSFER_LIMIT, runner.run(&object_key, &cancel)).await {
        Ok(done) => done.map(drop).map_err(|e| format!("Backup failed: {e}")),
        Err(_) => Err("The transfer did not finish in time.".to_string()),
    }
}

#[host_task]
pub async fn download_volume(source: VolumeSource, store: BackupStore, object_key: String) -> Result<(), String> {
    let executor = ctx::executor();
    let backup = standalone(source);
    let runner = VolumeBackupRunner::new(&executor, &backup, &store.0);
    let cancel = CancellationToken::new();
    match tokio::time::timeout(TRANSFER_LIMIT, runner.run_restore(&object_key, &cancel)).await {
        Ok(done) => done.map(drop).map_err(|e| format!("Restore failed: {e}")),
        Err(_) => Err("The transfer did not finish in time.".to_string()),
    }
}

/// The panel stops and starts the containers itself, as it has to remember what it stopped.
fn standalone(source: VolumeSource) -> VolumeBackup {
    VolumeBackup {
        source,
        service: VolumeServiceTarget::Standalone,
        turn_off: false,
    }
}

/// Keeps the `keep_latest` newest backups beside `current`.
#[host_task]
pub async fn prune_backups(
    store: BackupStore,
    directory: String,
    current: String,
    keep_latest: usize,
) -> Result<(), String> {
    retention::prune(&ctx::executor(), &store.0, &directory, &current, keep_latest)
        .await
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Removes what a broken upload left, which retention would otherwise count as a backup.
#[host_task]
pub async fn discard_backup(store: BackupStore, object_key: String) -> Result<(), String> {
    retention::delete(&ctx::executor(), &store.0, &object_key)
        .await
        .map_err(|e| e.to_string())
}

#[host_task]
pub async fn list_backups(store: BackupStore, directory: String) -> Result<Vec<StoredObject>, String> {
    retention::list(&ctx::executor(), &store.0, &directory)
        .await
        .map_err(|e| e.to_string())
}
