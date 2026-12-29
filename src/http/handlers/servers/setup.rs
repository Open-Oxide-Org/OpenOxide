use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::http::sse::{Event, EventStream};
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::actions;
use crate::http::dto::api::servers::ServerSetupResource;
use crate::http::dto::log_chunks::LogChunkQuery;
use crate::http::dto::servers::SetupRun;
use crate::models::{Server, ServerPolicy, ServerSetup, ServerSetupStatus, User};
use crate::services::log_files::{self, ChunkAt, LogChunk, LogKind};
use crate::services::log_watch;

const MAX_STREAM: Duration = Duration::from_secs(900);
const HISTORY_RUNS: u64 = 20;

/// The server's recent setup runs, newest first.
pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
) -> laravel::Result<Json<Vec<ServerSetupResource>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let runs = ServerSetup::query()
        .filter(ServerSetup::server_id.eq(server.id))
        .order_by(ServerSetup::id.desc())
        .limit(HISTORY_RUNS)
        .get()
        .await?;

    Ok(Json(runs.into_iter().map(ServerSetupResource::from).collect()))
}

/// Queues a setup run, or returns the one already in progress.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let setup = actions::servers::start_setup(&user, server).await?;

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "id": setup.id, "status": setup.status })),
    ))
}

/// Part of a setup run's output, the latest run unless `?setup=` names another.
pub async fn log(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<SetupRun>,
    Query(q): Query<LogChunkQuery>,
) -> laravel::Result<Json<LogChunk>> {
    user.authorize(ServerPolicy::view, &server).await?;
    let runs = ServerSetup::query().filter(ServerSetup::server_id.eq(server.id));
    let run = match query.setup {
        Some(id) => runs.filter(ServerSetup::id.eq(id)).first_or_fail().await?,
        None => runs.order_by(ServerSetup::id.desc()).first_or_fail().await?,
    };

    Ok(Json(log_files::chunk(run.log_path.as_deref(), q.at()).await))
}

/// Replays the end of a setup run's output, the latest one unless `?setup=` names another, and
/// follows it until it finishes. The first event of a long log says where it starts, and each
/// change of the run's status is announced, so no page has to ask. It never starts one.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<SetupRun>,
) -> laravel::Result<EventStream> {
    user.authorize(ServerPolicy::view, &server).await?;

    let runs = ServerSetup::query().filter(ServerSetup::server_id.eq(server.id));
    let latest = match query.setup {
        Some(id) => Some(runs.filter(ServerSetup::id.eq(id)).first_or_fail().await?),
        None => runs.order_by(ServerSetup::id.desc()).first().await?,
    };

    Ok(EventStream::channel(async move |sender| {
        let Some(setup) = latest else {
            let body = json!({ "ok": false, "message": "No setup has been started for this server." });
            sender.send(Event::new("done", Json(body))).await?;
            return Ok(());
        };

        let deadline = tokio::time::Instant::now() + MAX_STREAM;
        let mut changes = log_watch::changes(&LogKind::ServerSetup.path(setup.id)).await;
        let mut sent = None;
        let mut status = None;

        loop {
            let current = ServerSetup::query().find_or_fail(setup.id).await?;
            if status != Some(current.status) {
                status = Some(current.status);
                let body = json!({ "status": current.status });
                if sender.send(Event::new("status", Json(body))).await.is_err() {
                    return Ok(());
                }
            }
            let path = current.log_path.as_deref();
            let (text, start, size) = match sent {
                Some(from) => {
                    let (text, size) = log_files::read_from(path, from).await;
                    (text, from, size)
                }
                None => {
                    let tail = log_files::chunk(path, ChunkAt::Tail).await;
                    (tail.text, tail.start as usize, tail.offset as usize)
                }
            };

            if !text.is_empty() {
                let mut body = json!({ "stream": "stdout", "text": text });
                if sent.is_none() {
                    body["start"] = start.into();
                }
                sent = Some(size);
                if sender.send(Event::new("log", Json(body))).await.is_err() {
                    return Ok(());
                }
            }

            if current.status.is_finished() {
                let ok = current.status == ServerSetupStatus::Succeeded;
                let body = json!({ "ok": ok, "message": current.message });
                sender.send(Event::new("done", Json(body))).await?;
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(());
            }
            changes.wait().await;
        }
    }))
}
