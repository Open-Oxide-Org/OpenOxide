use axum::Extension;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::deployments::DeploymentOperation;
use crate::http::guards::ApiAccess;
use crate::http::handlers::deployments::visible;
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
) -> laravel::Result<(StatusCode, Json<DeploymentOperation>)> {
    let source = lookup::deployment(&user, id).await?;
    let service = lookup::service(&user, source.service_id).await?;
    let rollback = actions::deployments::rollback(&user, &service, &source).await?;

    Ok((StatusCode::ACCEPTED, Json(visible(rollback, &access).await)))
}
