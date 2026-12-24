//! The published `openoxide-host`, for a host that just enrolled.

use laravel::http::StatusCode;
use laravel::prelude::*;
use laravel::storage;

use crate::http::dto::agent_enrollment::AgentBinary;
use crate::http::dto::errors::ApiError;
use crate::services::agent::{self, releases};

pub async fn show(Query(query): Query<AgentBinary>, request: Request) -> laravel::Result<Vec<u8>> {
    let server = match request.bearer_token() {
        Some(token) => agent::authenticate_token(token).await,
        None => None,
    };
    if server.is_none() {
        return Err(ApiError::response(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Unauthorized",
        ));
    }
    if !releases::is_known_arch(&query.arch) {
        return Err(ApiError::not_found());
    }
    let release = releases::latest_for(&query.arch)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let bytes = storage::disk(&release.disk)?
        .get_with_limit(&release.storage_path, agent_grpc::MAX_UPDATE_BYTES)
        .await?;

    Ok(bytes.to_vec())
}
