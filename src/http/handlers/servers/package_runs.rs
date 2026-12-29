use std::time::Duration;

use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::db;
use laravel::http::sse::{Event, EventStream};
use laravel::http::{Json, StatusCode};
use laravel::model::{create, update};
use laravel::prelude::*;
use serde_json::json;

use crate::actions::server_leases;
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::log_chunks::LogChunkQuery;
use crate::http::dto::packages::{StorePackageRun, StreamFrom};
use crate::jobs::RunPackageOperation;
use crate::jobs::run_package_operation::{LEASE_SECONDS, lease_owner};
use crate::models::{PackageOperation, PackageRunStatus, Server, ServerPackageRun, ServerPolicy, User};
use crate::services::log_files::{ChunkAt, LogChunk};
use crate::services::{log_files, server};

const POLL: Duration = Duration::from_millis(300);
const MAX_STREAM: Duration = Duration::from_secs(900);
const KEPT_RUNS: usize = 20;

/// The server's newest run, so a reloaded page can pick it up again.
pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
) -> laravel::Result<Json<Option<ServerPackageRun>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let latest = ServerPackageRun::query()
        .filter(ServerPackageRun::server_id.eq(server.id))
        .order_by(ServerPackageRun::id.desc())
        .first()
        .await?;
    Ok(Json(latest))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<StorePackageRun>,
) -> laravel::Result<(StatusCode, Json<ServerPackageRun>)> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let names = form.names()?;
    // Refused from the name alone, before anything is sent to the host.
    if form.operation == PackageOperation::Remove
        && let Some((name, group)) = names
            .iter()
            .find_map(|name| Some((name, server::protected_packages::protection(name.as_str())?)))
    {
        let message = format!("{} is protected: it is part of {}.", name.as_str(), group.label());
        return Err(ApiError::response(StatusCode::CONFLICT, "package_protected", message));
    }

    let (server_id, user_id, operation) = (server.id, user.id, form.operation);
    let packages: Vec<String> = names.iter().map(|name| name.as_str().to_string()).collect();
    let run = db::transaction_with_attempts(3, async |_| {
        // Writing first serializes concurrent requests on both SQLite and Postgres.
        update!(Server::query().filter(Server::id.eq(server_id)) {
            updated_at: laravel::now(),
        })
        .await?;

        let busy = || {
            ApiError::response(
                StatusCode::CONFLICT,
                "server_busy",
                "Another operation is running on this server.",
            )
        };
        let unfinished = ServerPackageRun::query()
            .filter(ServerPackageRun::server_id.eq(server_id))
            .filter(ServerPackageRun::status.is_in([PackageRunStatus::Queued, PackageRunStatus::Running]))
            .exists()
            .await?;
        if unfinished {
            return Err(busy());
        }

        let unit = format!("openoxide-pkg-{}", laravel::str::random(16));
        let run = create!(ServerPackageRun {
            server_id: server_id,
            user_id: user_id,
            operation: operation,
            packages: laravel::db::Json(packages.clone()),
            unit: unit.as_str(),
        })
        .await?;
        if !server_leases::claim(server_id, &lease_owner(run.id), LEASE_SECONDS).await? {
            return Err(busy());
        }
        RunPackageOperation { run_id: run.id }.dispatch().await?;

        Ok(run)
    })
    .await?;
    prune(server.id).await?;

    AuditRecorded::emit(
        &user,
        operation.audit_action(),
        "infrastructure",
        "server",
        Some(&server.name),
        Some(&format!("{}: requested", run.summary())),
    )
    .await;

    Ok((StatusCode::ACCEPTED, Json(run)))
}

async fn prune(server_id: u64) -> laravel::Result<()> {
    let old: Vec<ServerPackageRun> = ServerPackageRun::query()
        .filter(ServerPackageRun::server_id.eq(server_id))
        .order_by(ServerPackageRun::id.desc())
        .get()
        .await?
        .into_iter()
        .skip(KEPT_RUNS)
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    ServerPackageRun::query()
        .filter(ServerPackageRun::id.is_in(old.iter().map(|run| run.id).collect::<Vec<_>>()))
        .delete()
        .await?;
    log_files::delete_all(old.into_iter().filter_map(|run| run.log_path).collect()).await;
    Ok(())
}

/// Part of a run's output.
pub async fn log(
    Authenticated(user): Authenticated<User>,
    Path((server_id, run_id)): Path<(u64, u64)>,
    Query(q): Query<LogChunkQuery>,
) -> laravel::Result<Json<LogChunk>> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::view, &server).await?;
    let run = ServerPackageRun::query()
        .filter(ServerPackageRun::server_id.eq(server_id))
        .find_or_fail(run_id)
        .await?;

    Ok(Json(log_files::chunk(run.log_path.as_deref(), q.at()).await))
}

/// Streams a run's output from `offset`, or from the end of its log, saying where that starts.
/// It never starts one.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, run_id)): Path<(u64, u64)>,
    Query(from): Query<StreamFrom>,
) -> laravel::Result<EventStream> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::view, &server).await?;
    let run = ServerPackageRun::query()
        .filter(ServerPackageRun::server_id.eq(server_id))
        .find_or_fail(run_id)
        .await?;

    Ok(EventStream::channel(async move |sender| {
        let deadline = tokio::time::Instant::now() + MAX_STREAM;
        let mut sent = from.offset.map(|offset| usize::try_from(offset).unwrap_or(usize::MAX));

        loop {
            // The status first: a finished run's log is complete by the time it says so.
            let current = ServerPackageRun::query().find_or_fail(run.id).await?;
            let path = current.log_path.as_deref();
            let (text, start, size) = match sent {
                Some(from) => {
                    let (text, size) = log_files::read_from(path, from).await;
                    (text, None, size)
                }
                None => {
                    let tail = log_files::chunk(path, ChunkAt::Tail).await;
                    (tail.text, Some(tail.start), tail.offset as usize)
                }
            };

            if !text.is_empty() {
                let mut body = json!({ "text": text, "offset": size });
                if let Some(start) = start {
                    body["start"] = start.into();
                }
                sent = Some(size);
                if sender.send(Event::new("log", Json(body))).await.is_err() {
                    return Ok(());
                }
            }
            if current.status.is_finished() {
                let ok = current.status == PackageRunStatus::Succeeded;
                let body = json!({ "ok": ok, "message": current.message });
                sender.send(Event::new("done", Json(body))).await?;
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(());
            }
            tokio::time::sleep(POLL).await;
        }
    }))
}
