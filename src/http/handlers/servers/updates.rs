use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::cache;
use laravel::http::Json;
use laravel::prelude::*;

use crate::models::{Server, ServerPolicy, User};
use crate::services::server_inspection::{self, Inspected, UpdatesReport};

const SAMPLE_TTL: Duration = Duration::from_secs(30);

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
) -> laravel::Result<Json<Inspected<UpdatesReport>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    // Shared by every tab: each look is an SSH round trip.
    let inspected = cache::remember(
        &server_inspection::updates_cache_key(server.id),
        SAMPLE_TTL,
        async || Ok(server_inspection::updates(&server).await),
    )
    .await?;

    Ok(Json(inspected))
}
