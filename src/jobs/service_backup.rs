use std::time::Duration;

use host_tasks::{
    BackupStore, DatabaseDumpReport, DumpDatabase, HostTask, LogicalDump, StoppedWorkload, TaskEvent,
    TransferDirection, TransferVolume, VolumeTransferReport, VolumeUsers, scale_to_zero, start_again, swarm_replicas,
    swarm_service,
};
use laravel::cache;
use laravel::db;
use laravel::db::Condition;
use laravel::model::update;
use laravel::prelude::*;
use laravel::queue::{Queueable, job};
use os::OsCli;
use os::docker::DockerCli;
use os::docker::query::filter::{ContainerFilter, ContainerStatus, VolumeFilter};
use os::exec::CommandExecutor;
use platform::utils::backup::database::{DatabaseDumper, ENCRYPTED_SUFFIX, S3Destination};
use platform::utils::backup::retention::StoredObject;
use platform::utils::backup::volume::VolumeSource;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::actions::backups::{logical_dump, target, volume_source};
use crate::actions::deployments::operation_lock;
use crate::events::BackupFailed;
use crate::listeners;
use crate::models::{
    Deployment, DeploymentStatus, InAppNotification, NotificationLevel, Project, ScheduleStatus, Server, Service,
    ServiceBackup, ServiceBackupRun, ServiceKind, SwarmTarget,
};
use crate::services::deploy::DatabaseDump;
use crate::services::deploy::swarm::distribute::spreads_across_nodes;
use crate::services::deploy::swarm::task_location::{Cluster, is_running, service_tasks, stack_of};
use crate::services::host_store;
use crate::services::log_files::{self, LogKind};
use crate::services::notifications::{self, NotificationEvent};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
use crate::services::server::tasks;
use crate::services::swarm;

const MAX_OUTPUT_CHARS: usize = 4000;
const NODE_QUERY_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a crashed transfer's record stays around for `failed` to read.
const JOURNAL_TTL: Duration = Duration::from_secs(2 * 24 * 60 * 60);

/// The two hosts of a transfer: Swarm services are scaled through `control`, a manager, while
/// volumes and containers are only reachable on `data`. One executor serves as both off a cluster.
#[derive(Clone, Copy)]
pub struct Hosts<'a> {
    pub control: &'a CommandExecutor,
    pub data: &'a CommandExecutor,
    /// The data host's own link, over which its agent can carry out a transfer itself.
    pub link: Option<&'a ServerExecutor>,
}

impl<'a> From<&'a CommandExecutor> for Hosts<'a> {
    fn from(executor: &'a CommandExecutor) -> Self {
        Self {
            control: executor,
            data: executor,
            link: None,
        }
    }
}

/// The servers behind [`Hosts`].
struct BackupNodes {
    control: Server,
    data: Server,
}

impl BackupNodes {
    fn single(server: Server) -> Self {
        Self {
            control: server.clone(),
            data: server,
        }
    }
}

/// History entries kept per rule.
const KEPT_RUNS: usize = 100;

/// Written before anything is stopped, so a worker that dies mid-transfer leaves a way back.
struct Journal {
    key: String,
    stopped: Vec<StoppedWorkload>,
}

impl Journal {
    fn new(service_id: u64, volume: &str) -> Self {
        Self {
            key: format!("backup-stopped:{service_id}:{volume}"),
            stopped: Vec::new(),
        }
    }

    async fn record(&mut self, item: StoppedWorkload) -> Result<(), String> {
        self.stopped.push(item);
        cache::put(&self.key, &self.stopped, JOURNAL_TTL)
            .await
            .map_err(|e| format!("Could not record what is being stopped: {e}"))
    }
}

pub fn lock_owner_key(run_id: &str) -> String {
    format!("backup-lock-owner:{run_id}")
}

// Jobs queued before the history table spell the variants capitalised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum BackupOperation {
    #[serde(alias = "Backup")]
    Backup,
    #[serde(alias = "Restore")]
    Restore,
}

/// The object a run used, anything that went wrong without failing it, and what the bucket holds
/// next to a new backup.
struct Outcome {
    object_key: String,
    warning: Option<String>,
    stored: Vec<StoredObject>,
}

#[derive(Queueable)]
pub struct RunServiceBackup {
    pub backup_id: u64,
    pub run_id: String,
    pub operation: BackupOperation,
}

#[job(timeout = 30.minutes())]
impl RunServiceBackup {
    pub async fn handle(self) -> laravel::Result<()> {
        let claimed = update!(ServiceBackup::query().filter(
            ServiceBackup::id.eq(self.backup_id)
                & ServiceBackup::run_id.eq(self.run_id.as_str())
                & ServiceBackup::last_status.eq(ScheduleStatus::Queued)
        ) {
            last_status: Some(ScheduleStatus::Running),
            updated_at: laravel::now(),
        })
        .await?;
        if claimed == 0 {
            return Ok(());
        }
        let backup = ServiceBackup::query().find_or_fail(self.backup_id).await?;
        let run = ServiceBackupRun::query().filter(self.history()).first().await?;
        update!(ServiceBackupRun::query().filter(self.history()) {
            status: ScheduleStatus::Running,
            started_at: Some(laravel::now()),
            updated_at: laravel::now(),
        })
        .await?;
        listeners::backup_changed(self.backup_id).await;

        let chosen_destination = run.as_ref().and_then(|run| run.destination_id);
        let (server, destination) = match target(&backup, chosen_destination).await? {
            Ok(target) => target,
            Err(reason) => return self.record(&backup, Err(reason.to_string())).await,
        };
        let service = Service::query().find_or_fail(backup.service_id).await?;
        // A restore carries its own choices; the rule may have been edited since it was queued.
        let restoring = run.as_ref().filter(|_| self.operation == BackupOperation::Restore);
        let restored_key = restoring
            .and_then(|run| run.object_key.clone())
            .or_else(|| backup.last_object_key.clone())
            .unwrap_or_default();
        let volume = restoring
            .and_then(|run| run.volume_name.clone())
            .unwrap_or_else(|| backup.volume_name.clone());
        let database = restoring.and_then(|run| run.database_name.clone());
        let dump = logical_dump(&service, &backup, &volume)
            .map(|dump| dump.map(|dump| dump.with_database(database.as_deref())));
        let restoring_dump = backup.compose_service.is_some()
            || !restored_key
                .strip_suffix(ENCRYPTED_SUFFIX)
                .unwrap_or(&restored_key)
                .ends_with(".tar");
        let object_key = match self.operation {
            // Redis keeps serving from its append-only file, so only a copy of its directory restores it.
            BackupOperation::Backup => match &dump {
                Some(Ok(dump)) if !is_redis(dump) => {
                    new_key(&backup, "database-backups", dump.dumper.file_extension()) + destination.object_suffix()
                }
                _ => new_key(&backup, "volume-backups", "tar") + destination.object_suffix(),
            },
            BackupOperation::Restore => restored_key,
        };
        let logical = match self.operation {
            BackupOperation::Backup => dump.as_ref().is_some_and(|dump| !dump.as_ref().is_ok_and(is_redis)),
            BackupOperation::Restore => dump.is_some() && restoring_dump,
        };
        // Boxed: with every kind of transfer inline, the job overflows a worker thread's stack.
        let transferred = Box::pin(async {
            let nodes = swarm_backup_nodes(&service, server, &volume, backup.compose_service.as_deref()).await?;
            let server = ServerExecutor::new(&nodes.data)?;
            let mut executor = server
                .command_executor()
                .await
                .map_err(|error| unreachable_node(&nodes.data, error))?;
            // A compose database has no directory shared with the host, so its dump has to be piped.
            if logical && backup.compose_service.is_some() && matches!(executor, CommandExecutor::Agent(_)) {
                executor = server.script_executor().await?;
            }
            // A dump is taken from the live container, so nothing is scaled for it.
            let control = match !logical && nodes.control.id != nodes.data.id {
                true => Some(command_executor(&nodes.control).await?),
                false => None,
            };
            let hosts = Hosts {
                control: control.as_ref().unwrap_or(&executor),
                data: &executor,
                link: Some(&server),
            };
            let s3 = destination.s3();
            destination.readable(&object_key)?;
            let keep_latest = usize::try_from(backup.keep_latest).unwrap_or_default();
            // A database directory is copied while stopped; a logical dump is taken from the live
            // container, which is also how old `.tar` backups of a database stay restorable.
            let warning = match (self.operation, &dump) {
                (BackupOperation::Backup, Some(Ok(dump))) if logical => {
                    dump_database(hosts, dump, &s3, &object_key, keep_latest).await?
                }
                (BackupOperation::Restore, Some(Ok(dump))) if logical => {
                    restore_database(hosts, dump, &s3, &object_key).await?;
                    None
                }
                (_, Some(Err(reason))) if logical => return Err(reason.clone()),
                (BackupOperation::Backup, _) => {
                    back_up(
                        hosts,
                        backup.service_id,
                        &volume,
                        &s3,
                        &object_key,
                        keep_latest,
                        backup.turn_off,
                    )
                    .await?
                }
                (BackupOperation::Restore, _) => {
                    transfer(
                        hosts,
                        self.operation,
                        backup.service_id,
                        &volume,
                        &s3,
                        &object_key,
                        backup.turn_off,
                    )
                    .await?;
                    None
                }
            };
            // Sizes and what retention removed are only history, so a failed listing is not an error.
            let stored = match object_key.rsplit_once('/') {
                Some((directory, _)) if self.operation == BackupOperation::Backup => {
                    Host::over(Some(&server), &executor)
                        .backups()
                        .list(BackupStore(s3.clone()), directory.to_string())
                        .await
                        .unwrap_or_default()
                }
                _ => Vec::new(),
            };
            Ok((warning, stored))
        });
        let stops_containers = match volume_source(backup.service_id, &volume) {
            Ok(VolumeSource::Directory(_)) => !logical,
            Ok(VolumeSource::Volume(_)) => self.operation == BackupOperation::Backup && backup.turn_off,
            Err(_) => false,
        };
        let result = match stops_containers {
            true => without_deployments(backup.service_id, &self.run_id, transferred).await?,
            false => transferred.await,
        }
        .map(|(warning, stored)| Outcome {
            object_key,
            warning: warning.map(|warning| destination.redact(warning)),
            stored,
        })
        .map_err(|error| destination.redact(error));

        self.record(&backup, result).await
    }

    pub async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        let backup = ServiceBackup::query().find_or_fail(self.backup_id).await?;
        // The worker died or timed out mid-transfer: containers it stopped stay stopped, and the
        // service's lock stays held until it expires, unless they are given back here.
        let error = match self.recover(&backup).await {
            Ok(()) => error.to_string(),
            Err(reason) => format!("{error}\nRecovery failed: {reason}"),
        };
        self.record(&backup, Err(error)).await
    }
}

impl RunServiceBackup {
    fn history(&self) -> Condition {
        ServiceBackupRun::service_backup_id.eq(self.backup_id) & ServiceBackupRun::run_id.eq(self.run_id.as_str())
    }

    /// Starts what an interrupted transfer stopped and frees the service lock it held.
    async fn recover(&self, backup: &ServiceBackup) -> Result<(), String> {
        let owner = cache::pull::<String>(&lock_owner_key(&self.run_id))
            .await
            .map_err(|e| e.to_string())?;
        let volume = match ServiceBackupRun::query()
            .filter(self.history())
            .first()
            .await
            .map_err(|e| e.to_string())?
            .and_then(|run| run.volume_name)
        {
            Some(volume) if self.operation == BackupOperation::Restore => volume,
            _ => backup.volume_name.clone(),
        };
        let journal = Journal::new(backup.service_id, &volume);
        let stopped = cache::get::<Vec<StoppedWorkload>>(&journal.key)
            .await
            .map_err(|e| e.to_string())?;
        let result = match stopped {
            None => Ok(()),
            Some(stopped) => self.restart(backup, &volume, &stopped).await,
        };
        if let Some(owner) = owner {
            let lock = cache::restore_lock(&operation_lock(backup.service_id), &owner).map_err(|e| e.to_string())?;
            lock.release().await.map_err(|e| e.to_string())?;
        }
        result
    }

    async fn restart(&self, backup: &ServiceBackup, volume: &str, stopped: &[StoppedWorkload]) -> Result<(), String> {
        let service = Service::query()
            .find_or_fail(backup.service_id)
            .await
            .map_err(|e| e.to_string())?;
        let (server, _) = target(backup, None).await.map_err(|e| e.to_string())??;
        // With its services scaled to zero no task says where the data is, and none is needed to
        // scale them back.
        let nodes = if stopped
            .iter()
            .all(|item| matches!(item, StoppedWorkload::Service { .. }))
        {
            BackupNodes::single(match service.runs_on_cluster() {
                true => swarm::resolve(&server).await?.control,
                false => server,
            })
        } else {
            swarm_backup_nodes(&service, server, volume, backup.compose_service.as_deref()).await?
        };
        let data = command_executor(&nodes.data).await?;
        let control = match nodes.control.id != nodes.data.id {
            true => Some(command_executor(&nodes.control).await?),
            false => None,
        };
        let hosts = Hosts {
            control: control.as_ref().unwrap_or(&data),
            data: &data,
            link: None,
        };
        restart_stopped(hosts, backup.service_id, volume).await
    }

    /// Records the outcome unless a newer run has taken over the backup.
    async fn record(&self, backup: &ServiceBackup, result: Result<Outcome, String>) -> laravel::Result<()> {
        let (status, output, used_key, stored) = match result {
            Ok(Outcome {
                object_key,
                warning,
                stored,
            }) => {
                let verb = match self.operation {
                    BackupOperation::Backup => "Backed up to",
                    BackupOperation::Restore => "Restored from",
                };
                let mut output = format!("{verb} {object_key}");
                if let Some(warning) = warning {
                    output = format!("{output}\n{warning}");
                }
                (ScheduleStatus::Succeeded, output, Some(object_key), stored)
            }
            Err(error) => (ScheduleStatus::Failed, error, None, Vec::new()),
        };
        let last_object_key = match self.operation {
            BackupOperation::Backup => used_key.clone().or_else(|| backup.last_object_key.clone()),
            BackupOperation::Restore => backup.last_object_key.clone(),
        };
        let output: String = output.chars().take(MAX_OUTPUT_CHARS).collect();
        // History goes first, so the page that reloads on the rule's change already sees it.
        self.record_history(status, &output, used_key.as_deref(), &stored)
            .await?;
        let server = backup_server(backup.service_id).await?;
        let recorded = db::transaction(async |_| {
            let recorded = update!(ServiceBackup::query().filter(
                ServiceBackup::id.eq(self.backup_id)
                    & ServiceBackup::run_id.eq(self.run_id.as_str())
                    & ServiceBackup::last_status.is_in(ScheduleStatus::ACTIVE)
            ) {
                last_status: Some(status),
                last_object_key: last_object_key.as_deref(),
                last_run_at: Some(laravel::now()),
                updated_at: laravel::now(),
            })
            .await?;
            if recorded > 0 {
                let kept = ServiceBackup::query().find_or_fail(self.backup_id).await?.log_path;
                // Only a log on a host is written again; a panel file may move to the host now.
                let current = kept.as_deref().filter(|path| host_store::parse(path).is_some());
                let path = log_files::save(
                    server.as_ref(),
                    LogKind::ServiceBackup,
                    self.backup_id,
                    current,
                    &output,
                )
                .await?;
                if kept.as_deref() != Some(path.as_str()) {
                    update!(ServiceBackup::query().filter(ServiceBackup::id.eq(self.backup_id)) {
                        log_path: Some(path.as_str()),
                    })
                    .await?;
                    log_files::delete(kept.as_deref()).await;
                }
            }
            Ok(recorded)
        })
        .await?;
        listeners::backup_changed(self.backup_id).await;
        if recorded > 0 {
            self.announce(backup, status, &output).await?;
        }

        Ok(())
    }

    async fn record_history(
        &self,
        status: ScheduleStatus,
        output: &str,
        object_key: Option<&str>,
        stored: &[StoredObject],
    ) -> laravel::Result<()> {
        let Some(mut run) = ServiceBackupRun::query()
            .filter(self.history() & ServiceBackupRun::status.is_in(ScheduleStatus::ACTIVE))
            .first()
            .await?
        else {
            return Ok(());
        };
        let size = stored
            .iter()
            .find(|object| Some(object.key.as_str()) == object_key)
            .map(|object| i64::try_from(object.size).unwrap_or(i64::MAX));
        let object_key = object_key.map(str::to_string).or_else(|| run.object_key.clone());
        let server = match ServiceBackup::find(self.backup_id).await? {
            Some(backup) => backup_server(backup.service_id).await?,
            None => None,
        };
        let current = run.log_path.as_deref();
        let log_path = log_files::save(server.as_ref(), LogKind::BackupRun, run.id, current, output).await?;
        update!(run {
            status: status,
            log_path: Some(log_path.as_str()),
            object_key: object_key.as_deref(),
            size_bytes: size,
            finished_at: Some(laravel::now()),
        })
        .await?;

        let runs = ServiceBackupRun::query()
            .filter(ServiceBackupRun::service_backup_id.eq(self.backup_id))
            .order_by(ServiceBackupRun::id.desc())
            .get()
            .await?;
        // Only a listing that shows the new object can be trusted to say which others are gone.
        if let Some((directory, _)) = run.object_key.as_deref().and_then(|key| key.rsplit_once('/'))
            && run.size_bytes.is_some()
        {
            let pruned: Vec<u64> = runs
                .iter()
                .filter(|old| old.destination_id == run.destination_id && !old.pruned)
                .filter(|old| {
                    old.object_key.as_deref().is_some_and(|key| {
                        key.rsplit_once('/').is_some_and(|(parent, _)| parent == directory)
                            && !stored.iter().any(|object| object.key == key)
                    })
                })
                .map(|old| old.id)
                .collect();
            if !pruned.is_empty() {
                update!(ServiceBackupRun::query().filter(ServiceBackupRun::id.is_in(pruned)) { pruned: true }).await?;
            }
        }
        let expired: Vec<u64> = runs.iter().skip(KEPT_RUNS).map(|run| run.id).collect();
        if !expired.is_empty() {
            log_files::delete_all(
                runs.iter()
                    .skip(KEPT_RUNS)
                    .filter_map(|run| run.log_path.clone())
                    .collect(),
            )
            .await;
            ServiceBackupRun::query()
                .filter(ServiceBackupRun::id.is_in(expired))
                .delete()
                .await?;
        }

        Ok(())
    }

    async fn announce(&self, backup: &ServiceBackup, status: ScheduleStatus, output: &str) -> laravel::Result<()> {
        let Some(service) = Service::find(backup.service_id).await? else {
            return Ok(());
        };
        let Some(project) = Project::find(service.project_id).await? else {
            return Ok(());
        };
        let noun = match self.operation {
            BackupOperation::Backup => "Backup",
            BackupOperation::Restore => "Restore",
        };
        let (level, verb) = match status {
            ScheduleStatus::Succeeded => (NotificationLevel::Success, "succeeded"),
            _ => (NotificationLevel::Error, "failed"),
        };
        if status != ScheduleStatus::Succeeded && self.operation == BackupOperation::Backup {
            let _ = BackupFailed {
                service_id: service.id,
                backup_id: backup.id,
                output: output.to_string(),
            }
            .dispatch()
            .await;
        }
        let title = format!("{noun} {} {verb} ({})", backup.name, service.name);
        InAppNotification::push(
            project.user_id,
            project.workspace_id,
            level,
            &title,
            output,
            Some(&format!("/services/{}", service.id)),
        )
        .await;
        let event = match service.kind {
            ServiceKind::Database => NotificationEvent::DatabaseBackup,
            _ => NotificationEvent::VolumeBackup,
        };
        notifications::dispatch_alert(project.user_id, event, &format!("[OpenOxide] {title}"), output).await;

        Ok(())
    }
}

/// Uploads a new backup, then applies retention to its siblings. A pruning failure is returned as a
/// warning because the new backup is already stored.
pub async fn back_up<'a>(
    hosts: impl Into<Hosts<'a>>,
    service_id: u64,
    volume: &str,
    destination: &S3Destination,
    object_key: &str,
    keep_latest: usize,
    turn_off: bool,
) -> Result<Option<String>, String> {
    let operation = BackupOperation::Backup;
    let hosts = hosts.into();
    let request = Transfer {
        operation,
        service_id,
        volume,
        destination,
        object_key,
        turn_off,
        keep_latest: Some(keep_latest),
    };
    // A linked host that holds everything does the whole thing, retention included.
    let copied = match request.in_one_task(hosts).await {
        Some(done) => done,
        None => {
            let copied = transfer_step_by_step(hosts, &request).await;
            match copied {
                Ok(()) => Ok(prune(hosts, destination, object_key, keep_latest).await),
                Err(error) => Err(error),
            }
        }
    };
    if let Err(error) = copied {
        // A broken stream can still upload a truncated object, which retention would count as a backup...
        let _ = Host::over(hosts.link, hosts.data)
            .backups()
            .discard(BackupStore(destination.clone()), object_key.to_string())
            .await;
        return Err(error);
    }
    copied
}

/// A pruning failure is a warning, as the new backup is already stored.
async fn prune(hosts: Hosts<'_>, destination: &S3Destination, object_key: &str, keep_latest: usize) -> Option<String> {
    let (directory, _) = object_key.rsplit_once('/')?;
    Host::over(hosts.link, hosts.data)
        .backups()
        .prune(
            BackupStore(destination.clone()),
            directory.to_string(),
            object_key.to_string(),
            keep_latest,
        )
        .await
        .err()
        .map(|error| format!("Old backups were not pruned: {error}"))
}

async fn logical(executor: &CommandExecutor, dump: &DatabaseDump) -> LogicalDump {
    LogicalDump {
        dumper: dump.dumper.clone(),
        scratch: dump.located_scratch(executor).await,
        compose: dump.compose.clone(),
    }
}

/// Streams a live logical dump of the database to S3, then applies retention like any other backup.
pub async fn dump_database<'a>(
    hosts: impl Into<Hosts<'a>>,
    dump: &DatabaseDump,
    destination: &S3Destination,
    object_key: &str,
    keep_latest: usize,
) -> Result<Option<String>, String> {
    let hosts = hosts.into();
    if let Some(done) = dump_in_one_task(hosts, dump, destination, object_key, keep_latest).await {
        return done;
    }
    Host::over(hosts.link, hosts.data)
        .backups()
        .upload_dump(
            logical(hosts.data, dump).await,
            BackupStore(destination.clone()),
            object_key.to_string(),
        )
        .await?;
    Ok(prune(hosts, destination, object_key, keep_latest).await)
}

/// Scratch lookup, dump and retention as one task. `None` when the host takes no such task.
async fn dump_in_one_task(
    hosts: Hosts<'_>,
    dump: &DatabaseDump,
    destination: &S3Destination,
    object_key: &str,
    keep_latest: usize,
) -> Option<Result<Option<String>, String>> {
    let link = hosts.link?;
    if !tasks::takes_tasks(link).await {
        return None;
    }
    let task: HostTask = DumpDatabase {
        dump: LogicalDump {
            dumper: dump.dumper.clone(),
            scratch: dump.scratch.clone(),
            compose: dump.compose.clone(),
        },
        store: BackupStore(destination.clone()),
        object_key: object_key.to_string(),
        keep_latest,
    }
    .into();
    match tasks::on_link(link, &task, laravel::str::random(32), &mut |_| {}).await {
        Ok(Some(report)) => Some(
            serde_json::from_value::<DatabaseDumpReport>(report)
                .map(|report| report.warning)
                .map_err(|error| format!("Unreadable task report: {error}")),
        ),
        Ok(None) => None,
        Err(error) => Some(Err(error.to_string())),
    }
}

pub async fn restore_database<'a>(
    hosts: impl Into<Hosts<'a>>,
    dump: &DatabaseDump,
    destination: &S3Destination,
    object_key: &str,
) -> Result<(), String> {
    let hosts = hosts.into();
    Host::over(hosts.link, hosts.data)
        .backups()
        .load_dump(
            logical(hosts.data, dump).await,
            BackupStore(destination.clone()),
            object_key.to_string(),
        )
        .await
        .map_err(String::from)
}

fn is_redis(dump: &DatabaseDump) -> bool {
    matches!(dump.dumper, DatabaseDumper::Redis { .. })
}

/// `<prefix>/service-<id>/backup-<id>/[<file name>-]<UTC time>-<random>.<extension>`. Retention works
/// inside that last directory.
fn new_key(backup: &ServiceBackup, default_prefix: &str, extension: &str) -> String {
    let prefix = backup.prefix.as_deref().unwrap_or_default().trim_matches('/');
    let prefix = if prefix.is_empty() { default_prefix } else { prefix };
    let name = backup.file_name.as_deref().filter(|name| !name.is_empty());
    let name = name.map(|name| format!("{name}-")).unwrap_or_default();
    format!(
        "{prefix}/service-{}/backup-{}/{name}{}-{}.{extension}",
        backup.service_id,
        backup.id,
        laravel::now().strftime("%Y%m%dT%H%M%SZ"),
        laravel::str::random(8),
    )
}

/// A deployment would recreate the database container in the middle of the copy.
async fn without_deployments<T>(
    service_id: u64,
    run_id: &str,
    work: impl Future<Output = Result<T, String>>,
) -> laravel::Result<Result<T, String>> {
    let busy = || Err("The service is being deployed or changed. Try again later.".to_string());
    let lock = cache::lock(&operation_lock(service_id), 35.minutes())?;
    // `failed` can only release a lock whose owner it can look up.
    cache::put(&lock_owner_key(run_id), lock.owner(), JOURNAL_TTL).await?;
    let result = lock
        .get(async || {
            let deploying = Deployment::query()
                .filter(Deployment::service_id.eq(service_id) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
                .exists()
                .await?;
            Ok::<_, laravel::Error>(if deploying { busy() } else { work.await })
        })
        .await;
    cache::forget(&lock_owner_key(run_id)).await?;

    Ok(result?.unwrap_or_else(busy))
}

/// What one transfer is asked to do.
struct Transfer<'r> {
    operation: BackupOperation,
    service_id: u64,
    volume: &'r str,
    destination: &'r S3Destination,
    object_key: &'r str,
    turn_off: bool,
    /// Retention, after a backup.
    keep_latest: Option<usize>,
}

impl Transfer<'_> {
    /// Which containers have to be stopped while the files are copied.
    fn users(&self, source: &VolumeSource) -> Option<VolumeUsers> {
        match source {
            VolumeSource::Volume(_) if self.operation == BackupOperation::Backup && !self.turn_off => None,
            VolumeSource::Volume(name) => Some(VolumeUsers::Volume(name.clone())),
            // Docker's volume filter does not match bind sources.
            VolumeSource::Directory(_) => Some(VolumeUsers::Label(
                "openoxide.service_id".into(),
                self.service_id.to_string(),
            )),
        }
    }

    /// The whole transfer as one task, for a host that holds both the data and the services.
    /// `None` when it cannot take it, with nothing changed.
    async fn in_one_task(&self, hosts: Hosts<'_>) -> Option<Result<Option<String>, String>> {
        let link = hosts.link?;
        if !std::ptr::eq(hosts.control, hosts.data) || !tasks::takes_tasks(link).await {
            return None;
        }
        let source = match volume_source(self.service_id, self.volume) {
            Ok(source) => source,
            Err(error) => return Some(Err(error)),
        };
        let task: HostTask = TransferVolume {
            users: self.users(&source),
            source,
            direction: match self.operation {
                BackupOperation::Backup => TransferDirection::Upload,
                BackupOperation::Restore => TransferDirection::Download,
            },
            store: BackupStore(self.destination.clone()),
            object_key: self.object_key.to_string(),
            keep_latest: self.keep_latest,
        }
        .into();

        let mut journal = Journal::new(self.service_id, self.volume);
        let (stopping, mut stopped) = mpsc::unbounded_channel();
        let ran = async {
            let mut on_event = move |event: &TaskEvent| {
                if let TaskEvent::Stopping { workload } = event
                    && may_restart(self.service_id, workload)
                {
                    let _ = stopping.send(workload.clone());
                }
            };
            tasks::on_link(link, &task, laravel::str::random(32), &mut on_event).await
        };
        // Recorded as they are reported, so a worker that dies mid-transfer leaves a way back.
        let record = async {
            while let Some(workload) = stopped.recv().await {
                if let Err(error) = journal.record(workload).await {
                    tracing::warn!(%error, "a stopped workload was not recorded");
                }
            }
        };
        let (ran, ()) = tokio::join!(ran, record);

        let report = match ran {
            Ok(Some(report)) => serde_json::from_value::<VolumeTransferReport>(report)
                .map_err(|error| format!("Unreadable task report: {error}")),
            Ok(None) => return None,
            Err(error) => Err(error.to_string()),
        };
        Some(match report {
            Ok(report) => {
                if !report.left_stopped {
                    let _ = cache::forget(&journal.key).await;
                }
                match report.error {
                    Some(error) => Err(error),
                    None => Ok(report.warning),
                }
            }
            // The task ended without saying how: what it stopped is started from here.
            Err(error) => {
                let managers = OsCli::new(hosts.control).docker();
                let data = OsCli::new(hosts.data).docker();
                match start_again(&managers, &data, std::mem::take(&mut journal.stopped)).await {
                    Ok(()) => {
                        let _ = cache::forget(&journal.key).await;
                        Err(error)
                    }
                    Err(restart) => Err(format!("{error}\n{restart}")),
                }
            }
        })
    }
}

/// Streams a named volume or database directory to or from S3 on the data host.
/// A database directory is only consistent while its container is stopped, so it is stopped for
/// backups too; a named volume's containers are stopped to restore, and to back up with `turn_off`.
pub async fn transfer<'a>(
    hosts: impl Into<Hosts<'a>>,
    operation: BackupOperation,
    service_id: u64,
    volume: &str,
    destination: &S3Destination,
    object_key: &str,
    turn_off: bool,
) -> Result<(), String> {
    let hosts = hosts.into();
    let request = Transfer {
        operation,
        service_id,
        volume,
        destination,
        object_key,
        turn_off,
        keep_latest: None,
    };
    match request.in_one_task(hosts).await {
        Some(done) => done.map(drop),
        None => transfer_step_by_step(hosts, &request).await,
    }
}

/// [`transfer`] for a host that takes no tasks, or a cluster whose manager and data are apart.
async fn transfer_step_by_step(hosts: Hosts<'_>, request: &Transfer<'_>) -> Result<(), String> {
    let Hosts {
        control,
        data: executor,
        link,
    } = hosts;
    let &Transfer {
        operation,
        service_id,
        volume,
        destination,
        object_key,
        ..
    } = request;
    let source = volume_source(service_id, volume)?;
    let cli = OsCli::new(executor);
    let docker = cli.docker();
    Host::over(link, executor)
        .backups()
        .prepare_volume(source.clone())
        .await?;

    let users = request.users(&source).map(|users| match users {
        VolumeUsers::Volume(name) => ContainerFilter::volume(name),
        VolumeUsers::Label(name, value) => ContainerFilter::Label(name, value),
    });
    let users = match users {
        Some(filter) => docker
            .containers()
            .ps()
            .filter(ContainerFilter::Status(ContainerStatus::Running))
            .filter(filter)
            .list()
            .await
            .map_err(|e| format!("Could not list containers using {volume}: {e}"))?,
        None => Vec::new(),
    };

    let managers = OsCli::new(control).docker();
    // Files must not change underneath a process while they are copied or overwritten.
    let mut stopped = Journal::new(service_id, volume);
    let mut result = Ok(());
    for container in users {
        result = match swarm_service(&container.labels) {
            Some(service) if is_workload_of(service_id, service) => {
                scale_once(&managers, &docker, service, &mut stopped).await
            }
            // The data host names it, and the manager would scale whatever is named.
            Some(service) => Err(format!("{service} is a Swarm service that does not belong to this one")),
            None => match stopped.record(StoppedWorkload::Container(container.id.clone())).await {
                Ok(()) => docker
                    .container(&container.id)
                    .stop()
                    .run()
                    .await
                    .map(drop)
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e),
            },
        }
        .map_err(|e| format!("Could not stop a container using {volume}: {e}"));
        if result.is_err() {
            break;
        }
    }
    if result.is_ok() {
        let store = BackupStore(destination.clone());
        let object_key = object_key.to_string();
        result = match operation {
            BackupOperation::Backup => Host::over(link, executor)
                .backups()
                .upload_volume(source, store, object_key)
                .await
                .map_err(String::from),
            BackupOperation::Restore => Host::over(link, executor)
                .backups()
                .download_volume(source, store, object_key)
                .await
                .map_err(String::from),
        };
    }
    if let Err(e) = start_again(&managers, &docker, std::mem::take(&mut stopped.stopped)).await {
        result = Err(e);
    } else {
        let _ = cache::forget(&stopped.key).await;
    }
    result
}

/// Starts what a transfer of `volume` stopped and never started again, because its worker died.
pub async fn restart_stopped<'a>(hosts: impl Into<Hosts<'a>>, service_id: u64, volume: &str) -> Result<(), String> {
    let hosts = hosts.into();
    let journal = Journal::new(service_id, volume);
    let Some(stopped) = cache::get::<Vec<StoppedWorkload>>(&journal.key)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    let control = OsCli::new(hosts.control).docker();
    let stopped = stopped
        .into_iter()
        .filter(|workload| may_restart(service_id, workload))
        .collect();
    start_again(&control, &OsCli::new(hosts.data).docker(), stopped).await?;
    cache::forget(&journal.key).await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Whether a Swarm service name a host reported is one a deployment of `service_id` creates.
pub fn is_workload_of(service_id: u64, name: &str) -> bool {
    let app = format!("openoxide-svc-{service_id}");
    let stack = format!("{service_id}_");
    name == app || name.strip_prefix(&app).is_some_and(|rest| rest.starts_with(['_', '-'])) || name.starts_with(&stack)
}

/// Containers are started on the host that reported them; a service is scaled by the manager, so
/// it has to be this one's.
fn may_restart(service_id: u64, workload: &StoppedWorkload) -> bool {
    match workload {
        StoppedWorkload::Container(_) => true,
        StoppedWorkload::Service { name, .. } => {
            let owned = is_workload_of(service_id, name);
            if !owned {
                tracing::warn!(service_id, workload = %name, "ignored a Swarm service the host should not have named");
            }
            owned
        }
    }
}

fn unreachable_node(server: &Server, error: impl std::fmt::Display) -> String {
    format!("Cannot reach {}: {error}", server.name)
}

async fn command_executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)
        .map_err(|error| unreachable_node(server, error))?
        .command_executor()
        .await
        .map_err(|error| unreachable_node(server, error))
}

/// Where a cluster service is scaled and where its data is. Anything that could leave the data on
/// more than one node is refused, so a copy is never taken from, or restored to, the wrong disk.
async fn swarm_backup_nodes(
    service: &Service,
    server: Server,
    volume: &str,
    component: Option<&str>,
) -> Result<BackupNodes, String> {
    if service.is_stack() {
        return stack_backup_nodes(service, server, volume, component).await;
    }
    if !service.on_swarm() {
        return Ok(BackupNodes::single(server));
    }
    let mut settings = service.swarm()?;
    if spreads_across_nodes(&settings, service.desired_replicas()) {
        return Err("A Swarm service can only be backed up with a single replica; scale it to 1 first.".into());
    }
    let control = swarm::resolve(&server).await?.control;
    let docker = swarm::docker(&control)?;
    let cluster = swarm::nodes(&docker, None).await?;
    if swarm::heal_pin(&mut settings, &control, &cluster).await? {
        let mut stored = service.clone();
        update!(stored {
            swarm_settings: Some(settings.to_json()),
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    // Healing already chose the node the pin means. A hostname several nodes share is left to the
    // running tasks to tell apart.
    let holder = settings.pinned_in(&cluster, None).map(|node| node.id.clone());
    let pinned = settings.pinned_node.clone().filter(|name| {
        holder.is_some() || settings.data_node_id().is_some() || cluster.iter().all(|node| node.hostname != *name)
    });
    let data = match pinned {
        Some(pinned) => {
            let missing = || format!("The data lives on node {pinned}. Add it as a server to back this service up.");
            let node = holder.ok_or_else(missing)?;
            if swarm::status(&docker).await?.node_id.as_ref() == Some(&node) {
                control.clone()
            } else {
                let owner = Project::query()
                    .find_or_fail(service.project_id)
                    .await
                    .map_err(|e| e.to_string())?
                    .user_id;
                swarm::node_server(&docker, owner, &node).await?.ok_or_else(missing)?
            }
        }
        _ if cluster.len() <= 1 => control.clone(),
        pinned => match task_servers(&docker, &control, service, None).await?.as_slice() {
            [node] => node.clone(),
            // Stopped, but its target still names the one node it may run on.
            [] if pinned.is_none() && service.swarm_target_on(&server) == SwarmTarget::Pinned => server,
            [] => {
                return Err(
                    "Which node holds the data is unknown. Start the service, or pin it to one node, and try again."
                        .into(),
                );
            }
            nodes => return Err(several_nodes(nodes)),
        },
    };
    Ok(BackupNodes { control, data })
}

/// A stack places its own services, so its data is wherever its running tasks are.
async fn stack_backup_nodes(
    service: &Service,
    server: Server,
    volume: &str,
    component: Option<&str>,
) -> Result<BackupNodes, String> {
    if server.swarm_role.is_none() {
        return Ok(BackupNodes::single(server));
    }
    let control = swarm::resolve(&server).await?.control;
    let docker = swarm::docker(&control)?;
    if swarm::nodes(&docker, None).await?.len() <= 1 {
        return Ok(BackupNodes::single(control));
    }
    let mut nodes = task_servers(&docker, &control, service, component).await?;
    // Services spread over nodes usually still keep each volume on only one of them.
    if nodes.len() > 1 && component.is_none() {
        let mut holders = Vec::new();
        for node in &nodes {
            if has_volume(node, volume).await? {
                holders.push(node.clone());
            }
        }
        if !holders.is_empty() {
            nodes = holders;
        }
    }
    let data = match nodes.as_slice() {
        [node] => node.clone(),
        [] => {
            return Err(format!(
                "No task of stack {} is running, so the node holding {volume} is unknown. Start the stack and try again.",
                stack_of(service)
            ));
        }
        nodes => return Err(several_nodes(nodes)),
    };
    Ok(BackupNodes { control, data })
}

/// The distinct servers running the service's tasks, or those of one stack member.
async fn task_servers(
    docker: &DockerCli,
    control: &Server,
    service: &Service,
    component: Option<&str>,
) -> Result<Vec<Server>, String> {
    let tasks = service_tasks(docker, service, component).await?;
    let cluster = Cluster::read(docker, control).await?;
    let stack = stack_of(service);
    let mut servers: Vec<Server> = Vec::new();
    for task in tasks.iter().filter(|task| is_running(task)) {
        let server = cluster.locate(&stack, task).await.server.ok_or_else(|| {
            format!(
                "The service runs on node {}. Add it as a server to back this service up.",
                task.node
            )
        })?;
        if !servers.iter().any(|known| known.id == server.id) {
            servers.push(server);
        }
    }
    Ok(servers)
}

async fn has_volume(server: &Server, volume: &str) -> Result<bool, String> {
    let executor = ServerExecutor::new(server).map_err(|error| unreachable_node(server, error))?;
    let listed = executor
        .docker(NODE_QUERY_TIMEOUT)
        .volumes()
        .list()
        .filter(VolumeFilter::Name(volume.to_string()))
        .list()
        .await
        .map_err(|error| unreachable_node(server, error))?;
    // Docker's name filter also matches substrings.
    Ok(listed.iter().any(|found| found.name == volume))
}

fn several_nodes(nodes: &[Server]) -> String {
    let names: Vec<&str> = nodes.iter().map(|node| node.name.as_str()).collect();
    format!(
        "The data could be on any of {}. Pin the service to one node and try again.",
        names.join(", ")
    )
}

/// Scales `service` to zero once, recording its replica count first.
async fn scale_once(control: &DockerCli, data: &DockerCli, service: &str, journal: &mut Journal) -> Result<(), String> {
    if journal
        .stopped
        .iter()
        .any(|item| matches!(item, StoppedWorkload::Service { name, .. } if name == service))
    {
        return Ok(());
    }
    let replicas = swarm_replicas(control, service).await?;
    // Recorded before scaling, so a partly applied scale is undone too.
    journal
        .record(StoppedWorkload::Service {
            name: service.to_string(),
            replicas,
        })
        .await?;
    scale_to_zero(control, data, service).await
}

/// The server a backup's output is about.
async fn backup_server(service_id: u64) -> laravel::Result<Option<Server>> {
    Ok(
        match Service::find(service_id).await?.and_then(|service| service.server_id) {
            Some(id) => Server::find(id).await?,
            None => None,
        },
    )
}
