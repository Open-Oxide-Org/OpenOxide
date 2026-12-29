use laravel::auth::Authenticated;
use laravel::http::StatusCode;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::actions::server_leases;
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::handlers::servers;
use crate::jobs::UpdateAgent;
use crate::models::{Server, ServerPolicy, User};
use crate::services::{agent, ssh};

pub async fn store(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Redirect> {
    user.authorize(ServerPolicy::update, &server).await?;

    if server_leases::is_held(&server) {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "server_busy",
            "Another operation is running on this server.",
        ));
    }

    // A live agent takes the update over its link; anything else is reinstalled over SSH.
    if !agent::is_live(&server) {
        if server.ssh_key_id.is_none() {
            invalid!(agent => "The agent is offline and the server has no SSH key to reinstall it with.");
        }
        if let Err(error) = ssh::ensure_reachable(&server).await {
            invalid!(agent => error);
        }
    }

    UpdateAgent { server_id: server.id }.dispatch().await?;

    AuditRecorded::on(&user, "server.agent_update", &server).await;

    Ok(redirect!(servers::index).with("status", "Agent update queued."))
}
