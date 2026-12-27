use axum::Extension;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::{lookup, services};
use crate::actions;
use crate::http::dto::api::services::ServiceResource;
use crate::http::guards::ApiAccess;
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<ServiceResource>> {
    let service = lookup::service(&user, id).await?;
    actions::services::restart(&user, service.id).await?;

    Ok(Json(services::resource(service.id, &access).await?))
}
