use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::cache;
use laravel::http::Json;
use laravel::prelude::*;

use crate::models::{Server, ServerPolicy, User};
use crate::services::server_inspection::{self, FirewallReport, Inspected};

const SAMPLE_TTL: Duration = Duration::from_secs(30);

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
) -> laravel::Result<Json<Inspected<FirewallReport>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    // Shared by every tab: each look is an SSH round trip.
    let inspected = cache::remember(&format!("servers.{}.firewall", server.id), SAMPLE_TTL, async || {
        Ok(server_inspection::firewall(&server).await)
    })
    .await?;

    Ok(Json(inspected))
}
