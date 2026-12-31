//! The dev inspector at `/dev/inspector`, for the panel's owner. Compiled only with `devtools`.

use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::queue::QueueManager;
use serde_json::{Value, json};

use super::dev_db::ensure_panel_admin;
use crate::events::DevPing;
use crate::jobs::dev_probe::DevProbe;
use crate::models::{Server, User};
use crate::services::agent::{self, AgentRegistry};
use crate::services::devtools::probes::{self, ProbeKind};
use crate::services::devtools::{buffer, queues as queue_rows, reverb};

#[laravel::query]
pub struct FeedQuery {
    pub epoch: Option<u64>,
    pub after: Option<u64>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct RetryJob {
    #[validate(required, max_length(64))]
    pub id: String,
}

#[laravel::input]
#[validate(authenticated)]
pub struct RunProbe {
    #[validate(required)]
    pub probe: ProbeKind,
    pub server_id: Option<u64>,
}

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    ensure_panel_admin(&user).await?;
    Ok(inertia::render("DevInspector", props! {}))
}

pub async fn feed(
    Authenticated(user): Authenticated<User>,
    Query(query): Query<FeedQuery>,
) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    let feed = buffer().feed(query.epoch.unwrap_or(0), query.after.unwrap_or(0));
    Ok(Json(json!(feed)))
}

pub async fn show(Authenticated(user): Authenticated<User>, Path(id): Path<String>) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    let spans = buffer().trace(&id).ok_or_else(|| laravel::abort(404))?;
    Ok(Json(json!({ "spans": spans })))
}

pub async fn destroy(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    buffer().clear();
    Ok(Json(json!({ "ok": true })))
}

pub async fn queues(
    Authenticated(user): Authenticated<User>,
    manager: Inject<QueueManager>,
) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    Ok(Json(json!(queue_rows::snapshot(&manager).await?)))
}

pub async fn retry(
    Authenticated(user): Authenticated<User>,
    Valid(input): Valid<RetryJob>,
) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    if !queue_rows::has_failed(&input.id).await? {
        return Err(laravel::abort(404));
    }
    let executable = std::env::current_exe()?;
    let result = tokio::task::spawn_blocking(move || queue_rows::retry(executable, &input.id)).await?;
    result.map_err(laravel::Error::msg)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn forget(Authenticated(user): Authenticated<User>, Path(id): Path<String>) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    if !queue_rows::forget(&id).await? {
        return Err(laravel::abort(404));
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn clear_tests(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    Ok(Json(json!({ "deleted": queue_rows::clear_tests().await? })))
}

pub async fn channels(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    Ok(Json(match reverb::channels().await {
        Ok(channels) => json!({ "channels": channels, "error": null }),
        Err(error) => json!({ "channels": [], "error": error }),
    }))
}

pub async fn agents(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    let registry = laravel::resolve::<AgentRegistry>().await?;
    let servers: Vec<Value> = Server::query()
        .order_by(Server::id.asc())
        .get()
        .await?
        .iter()
        .map(|server| {
            let path = registry.client(server.id).and_then(|client| client.path());
            json!({
                "id": server.id,
                "name": server.name,
                "host": server.host,
                "status": server.shown_status(),
                "osInfo": server.os_info,
                "transport": server.transport,
                "live": agent::is_live(server),
                "path": path.as_ref().map(|(path, _)| probes::path_name(path)),
                "rttMs": path.as_ref().map(|(_, rtt)| rtt.as_millis()),
            })
        })
        .collect();
    Ok(Json(json!({ "servers": servers })))
}

pub async fn probe(
    Authenticated(user): Authenticated<User>,
    Valid(input): Valid<RunProbe>,
) -> laravel::Result<Json<Value>> {
    ensure_panel_admin(&user).await?;
    let server = match input.server_id {
        Some(id) => Some(Server::find_or_fail(id).await?),
        None => None,
    };
    let outcome = match (input.probe, server) {
        (ProbeKind::Broadcast, _) => {
            DevPing { user_id: user.id }.dispatch().await?;
            json!({ "ok": true, "message": "Test event broadcast." })
        }
        (ProbeKind::TestJob, _) => {
            DevProbe { server_id: None }.dispatch().await?;
            json!({ "ok": true, "message": "Test job queued." })
        }
        (ProbeKind::Queued, Some(server)) => {
            DevProbe {
                server_id: Some(server.id),
            }
            .dispatch()
            .await?;
            json!({ "ok": true, "message": "Probe job queued; see Traces for how it went." })
        }
        (kind, Some(server)) => match probes::call(&server, kind).await {
            Ok(report) => json!({ "ok": true, "report": report }),
            Err(error) => json!({ "ok": false, "message": error }),
        },
        (_, None) => return Err(laravel::abort(422)),
    };
    Ok(Json(outcome))
}
