use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::http::sse::{Event, EventStream};
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::actions;
use crate::models::{Server, ServerPolicy, ServerSetup, ServerSetupStatus, User};
use crate::services::log_files;

const POLL: Duration = Duration::from_millis(400);
const MAX_STREAM: Duration = Duration::from_secs(900);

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

/// Streams the latest setup run's output; it never starts one.
pub async fn show(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<EventStream> {
    user.authorize(ServerPolicy::view, &server).await?;

    let latest = ServerSetup::query()
        .filter(ServerSetup::server_id.eq(server.id))
        .order_by(ServerSetup::id.desc())
        .first()
        .await?;

    Ok(EventStream::channel(async move |sender| {
        let Some(setup) = latest else {
            let body = json!({ "ok": false, "message": "No setup has been started for this server." });
            sender.send(Event::new("done", Json(body))).await?;
            return Ok(());
        };

        let deadline = tokio::time::Instant::now() + MAX_STREAM;
        let mut sent = 0usize;

        loop {
            let current = ServerSetup::query().find_or_fail(setup.id).await?;
            let (text, size) = log_files::read_from(current.log_path.as_deref(), sent).await;

            if size > sent {
                let body = json!({ "stream": "stdout", "text": text });
                sent = size;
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
            tokio::time::sleep(POLL).await;
        }
    }))
}
