use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;
use serde_json::{Value, json};

use super::lookup;
use crate::http::dto::errors::ApiError;
use crate::http::dto::services::ContainerLogsQuery;
use crate::http::handlers::projects::services::{container_logs, load_authorized_service};
use crate::models::{ServicePolicy, User};
use crate::services::deploy::mask_container_logs;

const MAX_LOG_BYTES: usize = 256 * 1024;

/// The last lines the containers printed, with the service's secrets masked.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Query(query): Query<ContainerLogsQuery>,
) -> laravel::Result<Json<Value>> {
    let service = lookup::service(&user, id).await?;
    let (service, executor) = load_authorized_service(&user, service.id, ServicePolicy::view).await?;
    let raw = container_logs(&service, &executor, &query).await?;
    let (text, truncated) = mask_container_logs(&service, &raw, MAX_LOG_BYTES)
        .await
        .map_err(|error| {
            tracing::warn!(service_id = service.id, %error, "API logs withheld: secrets could not be resolved");
            ApiError::response(
                StatusCode::CONFLICT,
                "logs_withheld",
                "The logs are withheld because the service's secrets could not be resolved to mask them.",
            )
        })?;

    Ok(Json(
        json!({ "service_id": service.id, "truncated": truncated, "text": text }),
    ))
}
