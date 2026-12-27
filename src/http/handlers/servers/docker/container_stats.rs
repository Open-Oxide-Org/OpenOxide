use std::time::Duration;

use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::cache;
use laravel::http::Json;

use super::administered;
use crate::http::dto::docker::{ContainerStats, DockerList};
use crate::models::User;
use crate::services::server::docker::{self, containers};
use crate::services::server::inspection::Inspected;

const SAMPLE_TTL: Duration = Duration::from_secs(4);

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<Inspected<DockerList<ContainerStats>>>> {
    let server = administered(&user, server_id).await?;
    // Shared by every polling tab. Failures are cached too, so a dead host is not retried by each.
    let sampled = cache::remember(&format!("servers.{}.docker.stats", server.id), SAMPLE_TTL, async || {
        let read = async { containers::stats(&docker::cli(&server, docker::LIST_TIMEOUT)?).await }.await;
        Ok(match read {
            Ok(items) => Inspected::Ready {
                report: DockerList { items },
            },
            Err(failure) => Inspected::Unavailable {
                reason: failure.to_string(),
            },
        })
    })
    .await?;
    Ok(Json(sampled))
}
