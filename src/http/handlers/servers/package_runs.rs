use std::time::Duration;

use agent_proto::rpc::UnitLogChunk;
use agent_proto::{Status, Streaming};
use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::db;
use laravel::http::sse::{Event, EventStream, Sender};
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
use crate::services::log_files::{ChunkAt, LogChunk, LogKind};
use crate::services::server::host_log::{self, HostLog};
use crate::services::server::package_tail::{LogTail, Pending};
use crate::services::{log_files, log_watch, server};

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
    let unit = format!("openoxide-pkg-{}", laravel::str::random(16));
    // Asked here, by the process that holds the link and will read the log for the page.
    let log_on_host = host_log::supported(&server, &unit).await;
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

        let run = create!(ServerPackageRun {
            server_id: server_id,
            user_id: user_id,
            operation: operation,
            packages: laravel::db::Json(packages.clone()),
            unit: unit.as_str(),
            log_on_host: log_on_host,
        })
        .await?;
        if !server_leases::claim(server_id, &lease_owner(run.id), LEASE_SECONDS).await? {
            return Err(busy());
        }
        RunPackageOperation { run_id: run.id }.dispatch().await?;

        Ok(run)
    })
    .await?;
    prune(&server).await?;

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

async fn prune(server: &Server) -> laravel::Result<()> {
    let mut old: Vec<ServerPackageRun> = ServerPackageRun::query()
        .filter(ServerPackageRun::server_id.eq(server.id))
        .order_by(ServerPackageRun::id.desc())
        .get()
        .await?
        .into_iter()
        .skip(KEPT_RUNS)
        .collect();
    // A run whose log the host still holds is kept, to be tried again with the next one.
    let mut unreachable = false;
    let mut kept = Vec::new();
    for run in old.iter().filter(|run| run.log_on_host) {
        unreachable = unreachable || !host_log::delete(server, &run.unit).await;
        if unreachable {
            kept.push(run.id);
        }
    }
    old.retain(|run| !kept.contains(&run.id));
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

    if !run.log_on_host {
        return Ok(Json(log_files::chunk(run.log_path.as_deref(), q.at()).await));
    }
    let chunk = HostLog::new(&server, &run).chunk(q.at()).await.ok_or_else(|| {
        let message = "The host that holds this log cannot be read right now.";
        ApiError::response(StatusCode::SERVICE_UNAVAILABLE, "host_unreachable", message)
    })?;
    Ok(Json(chunk))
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
        if run.log_on_host {
            return stream_from_host(sender, server, run, from.offset).await;
        }
        let deadline = tokio::time::Instant::now() + MAX_STREAM;
        let mut changes = log_watch::changes(&LogKind::PackageRun.path(run.id)).await;
        let mut tail = None;
        let mut asked = false;
        let mut sent = from.offset.map(|offset| usize::try_from(offset).unwrap_or(usize::MAX));

        loop {
            // The status first: a finished run's log is complete by the time it says so.
            let current = ServerPackageRun::query().find_or_fail(run.id).await?;
            // While a page watches, the host pushes the output instead of waiting for the job's reads.
            if !asked && current.status == PackageRunStatus::Running {
                asked = true;
                tail = LogTail::open(&server, &current).await;
            }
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
                return done(&sender, &current).await;
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(());
            }
            tokio::select! {
                () = changes.wait() => {}
                received = next(&mut tail) => {
                    let kept = match (received, tail.as_mut()) {
                        (Ok(Some(chunk)), Some(tail)) => tail.receive(chunk).await.unwrap_or_else(|error| {
                            tracing::warn!(%error, "could not copy the host's output");
                            false
                        }),
                        _ => false,
                    };
                    if !kept {
                        tail = None;
                    }
                }
            }
        }
    }))
}

async fn next(tail: &mut Option<LogTail>) -> Result<Option<UnitLogChunk>, Status> {
    match tail {
        Some(tail) => tail.next().await,
        None => std::future::pending().await,
    }
}

async fn done(sender: &Sender, run: &ServerPackageRun) -> laravel::Result<()> {
    let ok = run.status == PackageRunStatus::Succeeded;
    let body = json!({ "ok": ok, "message": run.message });
    sender.send(Event::new("done", Json(body))).await?;
    Ok(())
}

/// `false` when the page is gone.
async fn output(sender: &Sender, text: &str, offset: u64, start: Option<u64>) -> bool {
    if text.is_empty() {
        return true;
    }
    let mut body = json!({ "text": text, "offset": offset });
    if let Some(start) = start {
        body["start"] = start.into();
    }
    sender.send(Event::new("log", Json(body))).await.is_ok()
}

/// [`show`] for a run whose log stays on the host: what it pushes goes straight to the page.
async fn stream_from_host(
    sender: Sender,
    server: Server,
    run: ServerPackageRun,
    mut sent: Option<u64>,
) -> laravel::Result<()> {
    let deadline = tokio::time::Instant::now() + MAX_STREAM;
    let mut changes = log_watch::changes(&LogKind::PackageRun.path(run.id)).await;
    let mut live: Option<(Streaming<UnitLogChunk>, Pending)> = None;

    loop {
        // The status first: a finished run's log is complete by the time it says so.
        let current = ServerPackageRun::query().find_or_fail(run.id).await?;
        let finished = current.status.is_finished();
        let mut log = HostLog::new(&server, &current);
        let noted = log.notes_size().await;
        // The note of the command is written before the unit starts, so the host has nothing yet.
        let started = finished || (current.status == PackageRunStatus::Running && noted > 0);
        let mut complete = false;
        let mut unread = false;

        match sent {
            None if started => match log.chunk(ChunkAt::Tail).await {
                Some(tail) if !tail.text.is_empty() => {
                    if !output(&sender, &tail.text, tail.offset, Some(tail.start)).await {
                        return Ok(());
                    }
                    sent = Some(tail.offset);
                    complete = finished;
                }
                Some(_) => complete = finished,
                None => unread = true,
            },
            Some(from) if from < noted => {
                let from = usize::try_from(from).unwrap_or(usize::MAX);
                let (text, size) = log_files::read_from(current.log_path.as_deref(), from).await;
                if !output(&sender, &text, size as u64, None).await {
                    return Ok(());
                }
                sent = Some(size as u64);
            }
            _ => {}
        }

        let position = sent.and_then(|sent| sent.checked_sub(noted));
        if let Some(position) = position
            && !complete
            && (finished || (started && live.is_none()))
        {
            if finished {
                // It may not have delivered the last of it yet.
                live = None;
            } else {
                live = log
                    .follow(position)
                    .await
                    .map(|stream| (stream, Pending::new(position)));
            }
            // What is left of an ended run, or a poll of a host that cannot push.
            if live.is_none() {
                match log.read(position, None, usize::MAX).await {
                    Some((bytes, end)) => {
                        let text = String::from_utf8_lossy(&bytes);
                        if !output(&sender, &text, noted + end, None).await {
                            return Ok(());
                        }
                        sent = Some(noted + end);
                    }
                    None => unread = true,
                }
            }
        }

        if finished {
            if unread {
                let text = "The host that holds this log cannot be read right now.\n";
                output(&sender, text, sent.unwrap_or(noted), None).await;
            }
            return done(&sender, &current).await;
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(());
        }
        tokio::select! {
            () = changes.wait() => {}
            received = async {
                match live.as_mut() {
                    Some((stream, _)) => stream.message().await,
                    None => std::future::pending().await,
                }
            } => {
                let copied = sent.unwrap_or(noted).saturating_sub(noted);
                let taken = match (received, live.as_mut()) {
                    (Ok(Some(chunk)), Some((_, pending))) => pending.take(copied, chunk.offset, &chunk.data),
                    _ => None,
                };
                match taken {
                    Some((text, end)) => {
                        if !output(&sender, &text, noted + end, None).await {
                            return Ok(());
                        }
                        sent = Some(noted + end);
                    }
                    None => live = None,
                }
            }
        }
    }
}
