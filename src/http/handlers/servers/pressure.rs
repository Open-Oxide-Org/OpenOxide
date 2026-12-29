use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use crate::http::dto::errors::ApiError;
use crate::http::dto::pressure::ServerPressure;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::pressure::{self, PressureError};

pub async fn show(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<ServerPressure>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let point = pressure::read(&server).await.map_err(refusal)?;

    Ok(Json(point.into()))
}

fn refusal(error: PressureError) -> laravel::Error {
    let (status, code) = match &error {
        PressureError::AgentMissing => (StatusCode::CONFLICT, "agent_required"),
        PressureError::Unavailable(_) => (StatusCode::BAD_GATEWAY, "pressure_unavailable"),
    };
    ApiError::response(status, code, error.to_string())
}
