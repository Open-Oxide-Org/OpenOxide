use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use os::fail2ban::JailName;

use crate::http::dto::errors::ApiError;
use crate::models::{Server, ServerPolicy, User};
use crate::services::fail2ban::inspect::{self, JailDetail};
use crate::services::server::inspection;

pub(super) fn jail_name(text: &str) -> laravel::Result<JailName> {
    JailName::parse(text).ok_or_else(ApiError::not_found)
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, jail)): Path<(u64, String)>,
) -> laravel::Result<Json<JailDetail>> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::administer, &server).await?;
    let jail = jail_name(&jail)?;

    let unavailable = |reason| ApiError::response(StatusCode::BAD_GATEWAY, "fail2ban_unavailable", reason);
    let executor = inspect::executor(&server).await.map_err(unavailable)?;
    let detail = inspect::jail_detail(&executor, jail)
        .await
        .map_err(|error| unavailable(inspection::failure(&error)))?;

    Ok(Json(detail))
}
