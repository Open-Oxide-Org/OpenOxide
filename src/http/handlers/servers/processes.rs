use agent_proto::rpc::ProcessTable;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use crate::http::dto::errors::ApiError;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::processes::{self, ProcessError};

/// Command lines can carry secrets, so listing needs the same right as signalling.
pub async fn index(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<ProcessTable>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    Ok(Json(processes::list(&server).await.map_err(refusal)?))
}

pub(super) fn refusal(error: ProcessError) -> laravel::Error {
    let (status, code) = match &error {
        ProcessError::AgentMissing => (StatusCode::CONFLICT, "agent_required"),
        ProcessError::AgentOutdated => (StatusCode::CONFLICT, "agent_update_required"),
        ProcessError::Protected(_) => (StatusCode::FORBIDDEN, "process_protected"),
        ProcessError::Gone(_) => (StatusCode::NOT_FOUND, "process_gone"),
        ProcessError::Changed(_) => (StatusCode::CONFLICT, "process_changed"),
        ProcessError::Unavailable(_) => (StatusCode::BAD_GATEWAY, "processes_unavailable"),
    };
    ApiError::response(status, code, error.to_string())
}
