//! Closes deployments and schedule runs whose worker died, so they stop blocking new ones.

use std::convert::Infallible;
use std::time::Duration;

use laravel::cache;
use laravel::db;
use laravel::model::update;
use laravel::prelude::*;

use crate::actions::schedules::finish_runs;
use crate::config::timeouts::Timeouts;
use crate::jobs::{deploy_service, run_schedule};
use crate::listeners;
use crate::models::{Deployment, DeploymentStatus, Schedule, ScheduleRunRecord, ScheduleStatus, Server};
use crate::services::deploy::{host_task_key, stop_orphaned_task};
use crate::services::log_files::{self, LogKind};
use crate::services::server::executor::ServerExecutor;

/// How often a running job marks its row as alive.
const HEARTBEAT_EVERY: Duration = Duration::from_secs(15);
/// A running row silent this long has lost its worker.
const SILENT_AFTER_SECS: i64 = 180;
/// How long a schedule run may wait for a worker.
const SCHEDULE_QUEUE_SECS: i64 = 900;

const LOST_DEPLOYMENT: &str =
    "Deployment failed: the worker running it stopped responding, so it was closed automatically. Deploy again.";
const UNSTARTED_DEPLOYMENT: &str = "Deployment failed: no worker picked it up in time, so it was closed \
     automatically. Check that the queue worker is running, then deploy again.";
const LOST_RUN: &str = "The worker running this stopped responding, so the run was closed automatically.";
const UNSTARTED_RUN: &str = "No worker picked this run up in time, so it was closed automatically.";

/// Touches the deployment until dropped.
pub async fn deployment_heartbeat(deployment_id: u64) -> Infallible {
    loop {
        tokio::time::sleep(HEARTBEAT_EVERY).await;
        let beat = update!(Deployment::query()
            .filter(Deployment::id.eq(deployment_id) & Deployment::status.eq(DeploymentStatus::Running)) {
            updated_at: laravel::now(),
        })
        .await;
        if let Err(error) = beat {
            tracing::warn!(deployment_id, %error, "could not record the deployment heartbeat");
        }
    }
}

/// Touches the schedule run until dropped.
pub async fn run_heartbeat(run_id: &str) -> Infallible {
    loop {
        tokio::time::sleep(HEARTBEAT_EVERY).await;
        let beat = async {
            update!(Schedule::query()
                .filter(Schedule::run_id.eq(run_id) & Schedule::last_status.eq(ScheduleStatus::Running)) {
                updated_at: laravel::now(),
            })
            .await?;
            update!(ScheduleRunRecord::query().filter(
                ScheduleRunRecord::run_id.eq(run_id) & ScheduleRunRecord::status.eq(ScheduleStatus::Running)
            ) {
                updated_at: laravel::now(),
            })
            .await
        }
        .await;
        if let Err(error) = beat {
            tracing::warn!(run_id, %error, "could not record the schedule run heartbeat");
        }
    }
}

pub async fn recover_stale() -> laravel::Result<()> {
    recover_deployments().await?;
    recover_schedule_runs().await
}

async fn recover_deployments() -> laravel::Result<()> {
    let config = laravel::config();
    let timeouts = config.section::<Timeouts>();
    let silent = laravel::now() - SILENT_AFTER_SECS.seconds();
    let overdue = laravel::now() - (timeouts.deploy_job().as_secs() as i64 + SILENT_AFTER_SECS).seconds();
    let unstarted = laravel::now() - i64::from(timeouts.deploy_queue_secs).seconds();

    let stale = Deployment::query()
        .filter(
            (Deployment::status.eq(DeploymentStatus::Running)
                & (Deployment::updated_at.lt(silent) | Deployment::started_at.lt(overdue)))
                | (Deployment::status.eq(DeploymentStatus::Queued) & Deployment::created_at.lt(unstarted)),
        )
        .order_by(Deployment::id.asc())
        .get()
        .await?;

    for deployment in stale {
        let reason = if deployment.status == DeploymentStatus::Queued {
            UNSTARTED_DEPLOYMENT
        } else {
            LOST_DEPLOYMENT
        };
        // Before `fail`, which may queue the next deployment.
        if deployment.status == DeploymentStatus::Running {
            stop_left_tasks(deployment.service_id).await;
        }
        // One that cannot be closed must not keep the others blocked.
        if let Err(error) = deploy_service::fail(deployment.id, &[deployment.status], reason.to_string()).await {
            tracing::warn!(deployment_id = deployment.id, %error, "could not close the stale deployment");
        }
    }

    Ok(())
}

/// Cancels, by command id, the host tasks a lost worker recorded for this service. A host this
/// process holds no link to keeps its record for the next deployment to act on.
async fn stop_left_tasks(service_id: u64) {
    let stopped: laravel::Result<()> = async {
        for server in Server::query().get().await? {
            let key = host_task_key(service_id, server.id);
            if cache::get::<String>(&key).await?.is_none() {
                continue;
            }
            let stopped = match ServerExecutor::new(&server) {
                Ok(link) => stop_orphaned_task(&link, service_id).await,
                Err(error) => Err(error),
            };
            if let Err(error) = stopped {
                tracing::warn!(service_id, server_id = server.id, %error, "could not stop the lost deployment task");
            }
        }
        Ok(())
    }
    .await;
    if let Err(error) = stopped {
        tracing::warn!(service_id, %error, "could not look for lost deployment tasks");
    }
}

async fn recover_schedule_runs() -> laravel::Result<()> {
    let silent = laravel::now() - SILENT_AFTER_SECS.seconds();
    let unstarted = laravel::now() - SCHEDULE_QUEUE_SECS.seconds();

    let stale = ScheduleRunRecord::query()
        .filter(
            (ScheduleRunRecord::status.eq(ScheduleStatus::Running) & ScheduleRunRecord::updated_at.lt(silent))
                | (ScheduleRunRecord::status.eq(ScheduleStatus::Queued) & ScheduleRunRecord::updated_at.lt(unstarted)),
        )
        .get()
        .await?;

    for run in stale {
        let reason = if run.status == ScheduleStatus::Queued {
            UNSTARTED_RUN
        } else {
            LOST_RUN
        };
        let (schedule_id, run_id) = (run.schedule_id, run.run_id.clone());
        finish_runs(vec![run], ScheduleStatus::Failed, None, reason).await?;
        let path = LogKind::Schedule.path(schedule_id);
        let released = db::transaction(async |_| {
            let released = update!(Schedule::query().filter(
                Schedule::id.eq(schedule_id)
                    & Schedule::run_id.eq(run_id.as_str())
                    & Schedule::last_status.is_in(ScheduleStatus::ACTIVE)
            ) {
                last_status: Some(ScheduleStatus::Failed),
                log_path: Some(path.as_str()),
                last_run_at: Some(laravel::now()),
                updated_at: laravel::now(),
            })
            .await?;
            if released > 0 {
                log_files::write(&path, reason).await?;
            }
            Ok(released)
        })
        .await?;
        listeners::schedule_changed(schedule_id).await;
        if released > 0
            && let Some(schedule) = Schedule::find(schedule_id).await?
        {
            run_schedule::announce_failure(&schedule, reason).await;
        }
    }

    Ok(())
}
