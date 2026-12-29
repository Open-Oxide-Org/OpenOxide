use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::StatusCode;
use laravel::prelude::*;

use crate::events::AuditRecorded;
use crate::http::dto::systemd::RunUnitAction;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::systemd;

use super::systemd_units::{refusal, unit_name};

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Path((_, unit)): Path<(u64, String)>,
    Valid(form): Valid<RunUnitAction>,
) -> laravel::Result<StatusCode> {
    user.authorize(ServerPolicy::administer, &server).await?;
    let unit = unit_name(&unit)?;

    systemd::act(&server, &unit, form.action, form.acknowledged)
        .await
        .map_err(refusal)?;
    let detail: String = format!("{:?} {}", form.action, unit.as_str())
        .chars()
        .take(200)
        .collect();
    AuditRecorded::emit(
        &user,
        "server.unit_changed",
        "infrastructure",
        "server",
        Some(&server.name),
        Some(&detail),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}
