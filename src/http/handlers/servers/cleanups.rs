use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::task;
use os::DockerDiskUsage;
use serde::Serialize;

use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::server_cleanups::{RunCleanup, SaveCleanupSettings};
use crate::models::server_cleanup::{
    CleanupTrigger, ServerCleanupRun, ServerCleanupSettings, get_or_default_settings, list_runs_for_server,
    upsert_settings,
};
use crate::models::{AuditChange, Server, ServerPolicy, User};
use crate::services::server_cleanup::{self, CleanupError};

const RECENT_RUNS: u64 = 20;

#[derive(Serialize)]
pub struct CleanupReport {
    available: bool,
    error: Option<String>,
    disk_usage: Option<DockerDiskUsage>,
    settings: ServerCleanupSettings,
    runs: Vec<ServerCleanupRun>,
}

#[derive(Serialize)]
pub struct CleanupSettingsSaved {
    settings: ServerCleanupSettings,
}

#[derive(Serialize)]
pub struct CleanupRan {
    reclaimed_bytes: i64,
    disk_usage: Option<DockerDiskUsage>,
    run: ServerCleanupRun,
}

pub async fn show(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<CleanupReport>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let (disk_usage, error) = match server_cleanup::inspect_disk_usage(&server).await {
        Ok(usage) => (Some(usage), None),
        Err(reason) => (None, Some(reason)),
    };

    Ok(Json(CleanupReport {
        available: disk_usage.is_some(),
        error,
        disk_usage,
        settings: get_or_default_settings(server.id).await?,
        runs: list_runs_for_server(server.id, RECENT_RUNS).await?,
    }))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<SaveCleanupSettings>,
) -> laravel::Result<Json<CleanupSettingsSaved>> {
    user.authorize(ServerPolicy::update, &server).await?;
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
    user.authorize(ServerPolicy::update, &server).await?;

    // Spawned so leaving the page does not abandon a half-finished run.
    let pruning =
        task::spawn(async move { server_cleanup::run_cleanup(&server, &form.targets, CleanupTrigger::Manual).await });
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
        reclaimed_bytes: outcome.run.reclaimed_bytes,
        disk_usage: outcome.disk_usage,
        run: outcome.run,
    }))
}
