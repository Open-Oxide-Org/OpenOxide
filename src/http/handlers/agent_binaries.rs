//! The published `openoxide-host`, for a host that just enrolled.

use laravel::http::StatusCode;
use laravel::prelude::*;
use laravel::storage;

use crate::http::dto::agent_enrollment::AgentBinary;
use crate::http::dto::errors::ApiError;
use crate::services::agent::{self, enrollment, releases};

pub async fn show(Query(query): Query<AgentBinary>, request: Request) -> laravel::Result<Vec<u8>> {
    // A host that is enrolling needs the binary to make its key, so its unspent join token will do.
    let allowed = match request.bearer_token() {
        Some(token) => agent::authenticate_token(token).await.is_some() || enrollment::find(token).await?.is_some(),
        None => false,
    };
    if !allowed {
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
        .get_with_limit(&release.storage_path, agent_proto::MAX_UPDATE_BYTES)
        .await?;

    Ok(bytes.to_vec())
}
