use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::task;
use serde::Serialize;

use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::firewall::{UpdateFirewall, refusal_code};
use crate::http::dto::snapshot::Reread;
use crate::models::{Server, ServerPolicy, User};
use crate::services::firewall;
use crate::services::firewall::control::Operation;
use crate::services::server;
use crate::services::server::inspection::FirewallReport;
use crate::services::server::snapshot::{self, Kind, Snapshot};

#[derive(Serialize)]
pub struct FirewallChanged {
    pub warnings: Vec<String>,
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(reread): Query<Reread>,
) -> laravel::Result<Json<Snapshot<FirewallReport>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let administers = user.can(ServerPolicy::administer, &server).await?;
    let inspected = snapshot::read(server.id, Kind::Firewall, reread.forced(), move || {
        let server = server.clone();
        async move { server::inspection::firewall(&server).await }
    })
    .await?;

    // The cache is shared by everyone who views the server, so owners are dropped on the way out.
    Ok(Json(match administers {
        true => inspected,
        false => inspected.map(FirewallReport::without_process_owners),
    }))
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
    let applying = task::spawn(async move { firewall::control::apply(&target, operation, acknowledged).await });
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
