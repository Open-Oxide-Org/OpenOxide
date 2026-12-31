//! The data-moving steps of a service backup or restore, run beside the data. Which containers to
//! stop, and what to record, stays with the panel. Credentials travel only inside the request, which
//! is never stored.

use crate::services::backups::standalone;
use agent_proto_macros::host_service;
use std::fmt;
use std::time::Duration;

use os::exec::CommandExecutor;
use platform::utils::backup::database::{BackupRunner, DatabaseDumper, S3Destination, Scratch};
use platform::utils::backup::retention::{self, StoredObject};
use platform::utils::backup::volume::{VolumeBackupRunner, VolumeSource};
use tokio_util::sync::CancellationToken;

use crate::prelude::*;

#[host_service]
impl Backups {
    /// Streams a live dump of the database to the store. A failed dump leaves no object behind.
    #[task(UploadDatabaseDump)]
    async fn upload_dump(dump: LogicalDump, store: BackupStore, object_key: String) -> Result<(), String> {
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

    #[task(LoadDatabaseDump)]
    async fn load_dump(dump: LogicalDump, store: BackupStore, object_key: String) -> Result<(), String> {
        let executor = ctx::executor();
        let cancel = CancellationToken::new();
        let runner = dump.runner(&executor, &store.0);
        match tokio::time::timeout(TRANSFER_LIMIT, runner.run_restore(&object_key, &cancel)).await {
            Ok(done) => done.map(drop).map_err(|e| format!("Restore failed: {e}")),
            Err(_) => Err("The restore did not finish in time.".to_string()),
        }
    }

    /// [`upload_dump`] with the scratch directory looked up and retention applied, on the host.
    #[task(DumpDatabase)]
    async fn dump_and_prune(
        dump: LogicalDump,
        store: BackupStore,
        object_key: String,
        keep_latest: usize,
    ) -> Result<DatabaseDumpReport, String> {
        crate::services::transfer::database(dump, store, object_key, keep_latest).await
    }

    /// Stops what uses the volume, copies it, starts it again and applies retention, on the host.
    #[task(TransferVolume)]
    async fn transfer_volume(
        source: VolumeSource,
        direction: TransferDirection,
        /// What has to be stopped while the files are copied.
        users: Option<VolumeUsers>,
        store: BackupStore,
        object_key: String,
        /// Retention, after a backup.
        keep_latest: Option<usize>,
    ) -> Result<VolumeTransferReport, String> {
        crate::services::transfer::volume(source, direction, users, store, object_key, keep_latest).await
    }

    /// Makes sure rclone is there and the volume to copy exists, before anything is stopped for it.
    #[task(PrepareVolumeTransfer)]
    async fn prepare_volume(source: VolumeSource) -> Result<(), String> {
        crate::services::backups::prepare_volume(source).await
    }

    #[task(UploadVolume)]
    async fn upload_volume(source: VolumeSource, store: BackupStore, object_key: String) -> Result<(), String> {
        let executor = ctx::executor();
        let backup = standalone(source.clone());
        let runner = VolumeBackupRunner::new(&executor, &backup, &store.0);
        let cancel = CancellationToken::new();
        match tokio::time::timeout(TRANSFER_LIMIT, runner.run(&object_key, &cancel)).await {
            Ok(done) => done.map(drop).map_err(|e| format!("Backup failed: {e}")),
            Err(_) => Err("The transfer did not finish in time.".to_string()),
        }
    }

    #[task(DownloadVolume)]
    async fn download_volume(source: VolumeSource, store: BackupStore, object_key: String) -> Result<(), String> {
        let executor = ctx::executor();
        let backup = standalone(source.clone());
        let runner = VolumeBackupRunner::new(&executor, &backup, &store.0);
        let cancel = CancellationToken::new();
        match tokio::time::timeout(TRANSFER_LIMIT, runner.run_restore(&object_key, &cancel)).await {
            Ok(done) => done.map(drop).map_err(|e| format!("Restore failed: {e}")),
            Err(_) => Err("The transfer did not finish in time.".to_string()),
        }
    }

    /// Keeps the `keep_latest` newest backups beside `current`.
    #[task(PruneBackups)]
    async fn prune(store: BackupStore, directory: String, current: String, keep_latest: usize) -> Result<(), String> {
        retention::prune(&ctx::executor(), &store.0, &directory, &current, keep_latest)
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// Removes what a broken upload left, which retention would otherwise count as a backup.
    #[task(DiscardBackup)]
    async fn discard(store: BackupStore, object_key: String) -> Result<(), String> {
        retention::delete(&ctx::executor(), &store.0, &object_key)
            .await
            .map_err(|e| e.to_string())
    }

    #[task(ListBackups)]
    async fn list(store: BackupStore, directory: String) -> Result<Vec<StoredObject>, String> {
        retention::list(&ctx::executor(), &store.0, &directory)
            .await
            .map_err(|e| e.to_string())
    }
}

/// Where backups are kept, with the keys to it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BackupStore(pub S3Destination);

impl fmt::Debug for BackupStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Upload,
    Download,
}

/// Which running containers use a volume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeUsers {
    Volume(String),
    /// Docker's volume filter does not match bind sources, so those are found by a label.
    Label(String, String),
}

/// Something stopped for a transfer, and how to bring it back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoppedWorkload {
    Container(String),
    /// Swarm replaces a stopped task, so its service is scaled to zero instead.
    Service {
        name: String,
        replicas: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeTransferReport {
    /// Why the transfer failed; anything stopped was started again unless `left_stopped`.
    pub error: Option<String>,
    pub left_stopped: bool,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseDumpReport {
    /// Retention failed after the dump was stored.
    pub warning: Option<String>,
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
    pub(crate) fn runner<'a>(&'a self, executor: &'a CommandExecutor, store: &'a S3Destination) -> BackupRunner<'a> {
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

/// Shorter than the job timeout, so containers stopped for a transfer are always started again.
pub(crate) const TRANSFER_LIMIT: Duration = Duration::from_secs(25 * 60);
