//! Log files outlive their rows unless the delete paths remove them: a database cascade runs no
//! model code, so the paths are gathered before the delete and removed once it succeeded.

use std::collections::HashSet;

use crate::models::server_cleanup::ServerCleanupRun;
use crate::models::{
    AgentCommand, Deployment, PanelBackup, Schedule, ScheduleRunRecord, ServerPackageRun, ServerSetup, ServiceBackup,
    ServiceBackupRun, WorkflowRun,
};
use crate::services::log_files::{self, LogKind};

pub async fn deployments(ids: Vec<u64>) -> laravel::Result<Vec<String>> {
    let rows = Deployment::query().filter(Deployment::id.is_in(ids)).get().await?;
    Ok(rows.into_iter().filter_map(|row| row.log_path).collect())
}

pub async fn service(service_id: u64) -> laravel::Result<Vec<String>> {
    let mut paths: Vec<String> = Deployment::query()
        .filter(Deployment::service_id.eq(service_id))
        .get()
        .await?
        .into_iter()
        .filter_map(|row| row.log_path)
        .collect();

    let schedules = Schedule::query()
        .filter(Schedule::service_id.eq(Some(service_id)))
        .get()
        .await?;
    paths.extend(schedule_runs(schedules.iter().map(|schedule| schedule.id).collect()).await?);

    let backups = ServiceBackup::query()
        .filter(ServiceBackup::service_id.eq(service_id))
        .get()
        .await?;
    paths.extend(backup_runs(backups.iter().map(|backup| backup.id).collect()).await?);
    Ok(paths)
}

pub async fn schedule_runs(schedule_ids: Vec<u64>) -> laravel::Result<Vec<String>> {
    let rows = ScheduleRunRecord::query()
        .filter(ScheduleRunRecord::schedule_id.is_in(schedule_ids.clone()))
        .get()
        .await?;
    // A schedule's own last output goes with its runs, wherever it is kept.
    let kept = Schedule::query()
        .filter(Schedule::id.is_in(schedule_ids.clone()))
        .get()
        .await?;
    let own = schedule_ids.into_iter().map(|id| LogKind::Schedule.path(id));
    Ok(rows
        .into_iter()
        .filter_map(|row| row.log_path)
        .chain(kept.into_iter().filter_map(|row| row.log_path))
        .chain(own)
        .collect())
}

pub async fn workflow_runs(workflow_ids: Vec<u64>) -> laravel::Result<Vec<String>> {
    let rows = WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.is_in(workflow_ids))
        .get()
        .await?;
    Ok(rows.into_iter().filter_map(|row| row.log_path).collect())
}

pub async fn backup_runs(backup_ids: Vec<u64>) -> laravel::Result<Vec<String>> {
    let rows = ServiceBackupRun::query()
        .filter(ServiceBackupRun::service_backup_id.is_in(backup_ids.clone()))
        .get()
        .await?;
    let kept = ServiceBackup::query()
        .filter(ServiceBackup::id.is_in(backup_ids.clone()))
        .get()
        .await?;
    let own = backup_ids.into_iter().map(|id| LogKind::ServiceBackup.path(id));
    Ok(rows
        .into_iter()
        .filter_map(|row| row.log_path)
        .chain(kept.into_iter().filter_map(|row| row.log_path))
        .chain(own)
        .collect())
}

pub async fn server(server_id: u64) -> laravel::Result<Vec<String>> {
    let mut paths: Vec<String> = ServerSetup::query()
        .filter(ServerSetup::server_id.eq(server_id))
        .get()
        .await?
        .into_iter()
        .filter_map(|row| row.log_path)
        .collect();
    paths.extend(
        AgentCommand::query()
            .filter(AgentCommand::server_id.eq(server_id))
            .get()
            .await?
            .into_iter()
            .filter_map(|row| row.log_path),
    );
    paths.extend(
        ServerPackageRun::query()
            .filter(ServerPackageRun::server_id.eq(server_id))
            .get()
            .await?
            .into_iter()
            .filter_map(|row| row.log_path),
    );
    let schedules = Schedule::query()
        .filter(Schedule::server_id.eq(Some(server_id)))
        .get()
        .await?;
    paths.extend(schedule_runs(schedules.iter().map(|schedule| schedule.id).collect()).await?);
    paths.extend(
        ServerCleanupRun::query()
            .filter(ServerCleanupRun::server_id.eq(server_id))
            .get()
            .await?
            .into_iter()
            .filter_map(|row| row.log_path),
    );
    Ok(paths)
}

/// Removes the gathered files after their rows are gone.
pub async fn remove(paths: Vec<String>) {
    log_files::delete_all(paths).await;
}

/// Removes files whose row no longer exists (a user, project or other cascade took it).
pub async fn sweep_orphans() -> laravel::Result<()> {
    sweep(LogKind::Schedule, async |ids| {
        Ok(Schedule::query()
            .filter(Schedule::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::ServiceBackup, async |ids| {
        Ok(ServiceBackup::query()
            .filter(ServiceBackup::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::PanelBackup, async |ids| {
        Ok(PanelBackup::query()
            .filter(PanelBackup::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::CleanupRun, async |ids| {
        Ok(ServerCleanupRun::query()
            .filter(ServerCleanupRun::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::Deployment, async |ids| {
        Ok(Deployment::query()
            .filter(Deployment::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::PackageRun, async |ids| {
        Ok(ServerPackageRun::query()
            .filter(ServerPackageRun::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::ServerSetup, async |ids| {
        Ok(ServerSetup::query()
            .filter(ServerSetup::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::AgentCommand, async |ids| {
        Ok(AgentCommand::query()
            .filter(AgentCommand::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::ScheduleRun, async |ids| {
        Ok(ScheduleRunRecord::query()
            .filter(ScheduleRunRecord::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::BackupRun, async |ids| {
        Ok(ServiceBackupRun::query()
            .filter(ServiceBackupRun::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await?;
    sweep(LogKind::WorkflowRun, async |ids| {
        Ok(WorkflowRun::query()
            .filter(WorkflowRun::id.is_in(ids))
            .get()
            .await?
            .into_iter()
            .map(|row| row.id)
            .collect())
    })
    .await
}

async fn sweep(kind: LogKind, existing: impl AsyncFn(Vec<u64>) -> laravel::Result<Vec<u64>>) -> laravel::Result<()> {
    let files = log_files::list(kind).await;
    for chunk in files.chunks(500) {
        let kept: HashSet<u64> = existing(chunk.to_vec()).await?.into_iter().collect();
        for id in chunk.iter().filter(|id| !kept.contains(id)) {
            log_files::delete(Some(&kind.path(*id))).await;
        }
    }
    Ok(())
}
