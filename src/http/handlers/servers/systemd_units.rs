use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use os::service::UnitName;

use crate::http::dto::errors::ApiError;
use crate::http::dto::servers::UnitsQuery;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::inspection::Inspected;
use crate::services::server::systemd::{self, SystemdError, Text, Units};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<UnitsQuery>,
) -> laravel::Result<Json<Inspected<Units>>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    Ok(Json(
        systemd::units(&server, query.detail.map(Into::into).unwrap_or_default()).await,
    ))
}

/// The unit file, read-only. It can carry secrets, as `Environment=` lines do.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Path((_, unit)): Path<(u64, String)>,
) -> laravel::Result<Json<Text>> {
    user.authorize(ServerPolicy::administer, &server).await?;
    let unit = unit_name(&unit)?;

    Ok(Json(systemd::unit_file(&server, &unit).await.map_err(refusal)?))
}

pub(super) fn unit_name(value: &str) -> laravel::Result<UnitName> {
    UnitName::parse(value).ok_or_else(|| {
        ApiError::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unit_invalid",
            "That is not a service or timer name.",
        )
    })
}

pub(super) fn refusal(error: SystemdError) -> laravel::Error {
    let (status, code) = match &error {
        SystemdError::NotSystemd => (StatusCode::CONFLICT, "systemd_missing"),
        SystemdError::NotFound(_) => (StatusCode::NOT_FOUND, "unit_missing"),
        SystemdError::Protected(_) => (StatusCode::FORBIDDEN, "unit_protected"),
        SystemdError::Unacknowledged(_) => (StatusCode::CONFLICT, "unit_critical"),
        SystemdError::Failed(_) => (StatusCode::BAD_GATEWAY, "systemd_failed"),
    };
    ApiError::response(status, code, error.to_string())
}
