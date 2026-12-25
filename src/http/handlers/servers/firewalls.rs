use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::cache;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::task;
use serde::Serialize;

use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::firewall::{UpdateFirewall, refusal_code};
use crate::models::{Server, ServerPolicy, User};
use crate::services::firewall_control::{self, Operation};
use crate::services::server_inspection::{self, FirewallReport, Inspected};

const SAMPLE_TTL: Duration = Duration::from_secs(30);

#[derive(Serialize)]
pub struct FirewallChanged {
    pub warnings: Vec<String>,
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
) -> laravel::Result<Json<Inspected<FirewallReport>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    // Shared by every tab: each look is an SSH round trip.
    let inspected = cache::remember(
        &server_inspection::firewall_cache_key(server.id),
        SAMPLE_TTL,
        async || Ok(server_inspection::firewall(&server).await),
    )
    .await?;

    Ok(Json(inspected))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<UpdateFirewall>,
) -> laravel::Result<Json<FirewallChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let (operation, action) = if form.enabled {
        (
            Operation::Enable {
                allow_ssh: form.allow_ssh,
            },
            "server.firewall_enabled",
        )
    } else {
        (Operation::Disable, "server.firewall_disabled")
    };
    change(user, server, operation, form.acknowledge_restricted_ssh, action).await
}

/// Runs one firewall change and records it, whether or not the host carried it out.
pub(super) async fn change(
    user: User,
    server: Server,
    operation: Operation,
    acknowledged: bool,
    action: &str,
) -> laravel::Result<Json<FirewallChanged>> {
    // Spawned so leaving the page does not abandon a change between arming and disarming.
    let target = server.clone();
    let applying = task::spawn(async move { firewall_control::apply(&target, operation, acknowledged).await });
    let applied = applying.await??.map_err(|refused| {
        let (status, code) = refusal_code(&refused);
        ApiError::response(status, code, refused.to_string())
    })?;

    let detail = match &applied.error {
        Some(error) => format!("{} (failed: {error})", applied.detail),
        None => applied.detail.clone(),
    };
    let detail: String = detail.chars().take(500).collect();
    AuditRecorded::emit(
        &user,
        action,
        "infrastructure",
        "server",
        Some(&server.name),
        Some(&detail),
    )
    .await;

    match applied.error {
        Some(error) => Err(ApiError::response(StatusCode::BAD_GATEWAY, "firewall_failed", error)),
        None => Ok(Json(FirewallChanged {
            warnings: applied.warnings,
        })),
    }
}
