use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::servers::ServerSetupResource;
use crate::http::dto::errors::ApiError;
use crate::models::{ServerSetup, User};

/// The latest setup run; 404 until one has been started.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(server_id): Params<u64>,
) -> laravel::Result<Json<ServerSetupResource>> {
    let server = lookup::server(&user, server_id).await?;
    let setup = ServerSetup::query()
        .filter(ServerSetup::server_id.eq(server.id))
        .order_by(ServerSetup::id.desc())
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;

    Ok(Json(setup.into()))
}

/// Queues a setup run, or answers with the one already in progress.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    Params(server_id): Params<u64>,
) -> laravel::Result<(StatusCode, Json<ServerSetupResource>)> {
    let server = lookup::server(&user, server_id).await?;
    let setup = actions::servers::start_setup(&user, server).await?;
    let setup = ServerSetup::query().find_or_fail(setup.id).await?;

    Ok((StatusCode::ACCEPTED, Json(setup.into())))
}
