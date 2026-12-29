//! The journal of a server's host, for those who administer it: logs can hold secrets.

use laravel::auth::Authenticated;
use laravel::http::middleware::Throttle;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use super::{host_log_streams, host_log_units};
use crate::http::dto::errors::ApiError;
use crate::http::dto::host_logs::HostLogQuery;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::host_logs::{self, HostLogError, HostLogs};

pub fn routes(route: &mut Router) {
    // Following one server reads at most fifteen times a minute.
    let limit = || Throttle::per_minute(90).bucket("server-logs");

    route.get("/servers/{server}/logs", index).middleware(limit());
    route
        .get("/servers/{server}/logs/stream", host_log_streams::show)
        .middleware(limit());
    route
        .get("/servers/{server}/log-units", host_log_units::index)
        .middleware(limit());
}

pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<HostLogQuery>,
) -> laravel::Result<Json<HostLogs>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    Ok(Json(host_logs::read(&server, &query).await.map_err(refusal)?))
}

pub(super) fn refusal(error: HostLogError) -> laravel::Error {
    let (status, code) = match &error {
        HostLogError::Invalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_log_query"),
        HostLogError::Unavailable(_) => (StatusCode::BAD_GATEWAY, "logs_unavailable"),
    };
    ApiError::response(status, code, error.to_string())
}
