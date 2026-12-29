use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::task;
use os::DockerDiskUsage;
use serde::Serialize;

use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::server_cleanups::{RunCleanup, SaveCleanupSettings};
use crate::http::dto::snapshot::Reread;
use crate::models::server_cleanup::{
    CleanupRecord, CleanupTrigger, ServerCleanupSettings, get_or_default_settings, list_runs_for_server,
    upsert_settings,
};
use crate::models::{AuditChange, Server, ServerPolicy, User};
use crate::services::server;
use crate::services::server::cleanup::CleanupError;
use crate::services::server::inspection::Inspected;
use crate::services::server::snapshot::{self, Kind};

const RECENT_RUNS: u64 = 20;

#[derive(Serialize)]
pub struct CleanupReport {
    available: bool,
    error: Option<String>,
    disk_usage: Option<DockerDiskUsage>,
    settings: ServerCleanupSettings,
    runs: Vec<CleanupRecord>,
    measured_at: i64,
    stale: bool,
}

#[derive(Serialize)]
pub struct CleanupSettingsSaved {
    settings: ServerCleanupSettings,
}

#[derive(Serialize)]
pub struct CleanupRan {
    reclaimed_bytes: i64,
    disk_usage: Option<DockerDiskUsage>,
    run: CleanupRecord,
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(reread): Query<Reread>,
) -> laravel::Result<Json<CleanupReport>> {
    user.authorize(ServerPolicy::view, &server).await?;

    // Only Docker's answer is cached: settings and runs come from the database.
    let target = server.clone();
    let usage = snapshot::read(server.id, Kind::Cleanup, reread.forced(), move || {
        let server = target.clone();
        async move { server::cleanup::inspect_disk_usage(&server).await }
    })
    .await?;
    let (disk_usage, error) = match usage.inspected {
        Inspected::Ready { report } => (Some(report), None),
        Inspected::Unavailable { reason } => (None, Some(reason)),
    };

    let mut runs = Vec::new();
    for run in list_runs_for_server(server.id, RECENT_RUNS).await? {
        runs.push(run.into_record().await);
    }

    Ok(Json(CleanupReport {
        available: disk_usage.is_some(),
        error,
        disk_usage,
        settings: get_or_default_settings(server.id).await?,
        runs,
        measured_at: usage.measured_at,
        stale: usage.stale,
    }))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<SaveCleanupSettings>,
) -> laravel::Result<Json<CleanupSettingsSaved>> {
    user.authorize(ServerPolicy::administer, &server).await?;
    let before = get_or_default_settings(server.id).await?;
    let settings = upsert_settings(server.id, form.enabled, form.schedule.trim(), form.targets).await?;

    AuditRecorded::emit_changed(
        &user,
        "server.cleanup_settings_updated",
        "infrastructure",
        "server",
        Some(&server.name),
        None,
        AuditChange::between(&before, &settings).await,
    )
    .await;

    Ok(Json(CleanupSettingsSaved { settings }))
}

pub async fn run(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<RunCleanup>,
) -> laravel::Result<Json<CleanupRan>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    // Spawned so leaving the page does not abandon a half-finished run or its audit record.
    let pruning = task::spawn(async move {
        let outcome = server::cleanup::run_cleanup(&server, &form.targets, CleanupTrigger::Manual).await;
        let run = outcome.as_ref().map(|outcome| &outcome.run);
        server::cleanup::audit_manual_run(&user, &server, run).await;
        outcome
    });
    let outcome = pruning.await?.map_err(|error| match error {
        CleanupError::Failed(error) => error,
        busy @ CleanupError::AlreadyRunning => {
            ApiError::response(StatusCode::CONFLICT, "cleanup_running", busy.to_string())
        }
        empty @ CleanupError::NoTargets => {
            ApiError::response(StatusCode::UNPROCESSABLE_ENTITY, "no_targets", empty.to_string())
        }
    })?;

    Ok(Json(CleanupRan {
        reclaimed_bytes: outcome.run.run.reclaimed_bytes,
        disk_usage: outcome.disk_usage,
        run: outcome.run,
    }))
}
