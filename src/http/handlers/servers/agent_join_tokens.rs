use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::events::AuditRecorded;
use crate::models::{Server, ServerPolicy, User};
use crate::services::agent::{enrollment, releases};

/// The command shows the token once; only its hash is kept.
pub async fn store(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<Value>> {
    user.authorize(ServerPolicy::update, &server).await?;

    let issued = enrollment::issue(&server).await?;
    AuditRecorded::emit(
        &user,
        "server.agent_join_token_created",
        "infrastructure",
        "server",
        Some(&server.name),
        None,
    )
    .await;

    Ok(Json(json!({
        "token": issued.token,
        "expires_at": issued.expires_at,
        "command": format!(
            "curl -fsSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh \
             | OPENOXIDE_JOIN_TOKEN={} bash -s -- --agent {}",
            issued.token,
            releases::public_url(),
        ),
    })))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<Value>> {
    user.authorize(ServerPolicy::update, &server).await?;

    enrollment::revoke(&server).await?;
    AuditRecorded::emit(
        &user,
        "server.agent_join_token_revoked",
        "infrastructure",
        "server",
        Some(&server.name),
        None,
    )
    .await;

    Ok(Json(json!({ "revoked": true })))
}
