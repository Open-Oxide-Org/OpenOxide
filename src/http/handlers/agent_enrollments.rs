//! Unauthenticated by session: the join token in the body is the credential.

use laravel::http::StatusCode;
use laravel::model::update;
use laravel::prelude::*;

use crate::events::AuditRecorded;
use crate::http::dto::agent_enrollment::{EnrollAgent, EnrollmentBundle};
use crate::http::dto::errors::ApiError;
use crate::models::{AgentStatus, Server, User};
use crate::services::agent::{self, AgentRegistry, enrollment, mtls, releases};
use crate::services::ssh_agent;

fn refused() -> laravel::Error {
    ApiError::response(
        StatusCode::UNAUTHORIZED,
        "invalid_join_token",
        "The join token is invalid, expired or already used.",
    )
}

fn unavailable(message: impl Into<String>) -> laravel::Error {
    ApiError::response(StatusCode::UNPROCESSABLE_ENTITY, "enrollment_unavailable", message)
}

pub async fn store(registry: Inject<AgentRegistry>, Valid(input): Valid<EnrollAgent>) -> laravel::Result<String> {
    let token = enrollment::find(&input.token).await?.ok_or_else(refused)?;
    let mut server = Server::query().find_or_fail(token.server_id).await?;

    // Everything that can fail is checked before the token is spent.
    let arch = input.arch.as_str();
    let root = std::env::current_dir()?;
    releases::publish_staged(&root, arch).await?;
    let release = releases::latest_for(arch)
        .await?
        .ok_or_else(|| unavailable(format!("No openoxide-host build is published for {arch}.")))?;
    let tunnel = releases::tunnel_address_for(&server)
        .ok_or_else(|| unavailable("The panel has no tunnel listener; set OPENOXIDE_TUNNEL_LISTEN."))?;
    if !enrollment::consume(&token).await? {
        return Err(refused());
    }

    // A fresh secret: whatever host held the old one is no longer this server.
    let secret = agent::new_secret();
    update!(server {
        agent_token: Some(secret.as_str()),
        agent_status: AgentStatus::Disconnected,
        agent_held_version: None::<String>,
    })
    .await?;
    registry.disconnect(server.id);

    let agent_token = agent::bearer_token(&server).ok_or_else(|| unavailable("The server has no agent token."))?;
    let certs = mtls::issue_agent_certs(&server).map_err(unavailable)?;
    let fallback = releases::tunnel_fallback_for(&server);
    let allow_shell = laravel::config().section::<crate::config::agent::Agent>().allow_shell;
    let env = ssh_agent::host_env_file(
        &agent_token,
        Some(&tunnel),
        fallback.as_deref(),
        allow_shell,
        certs.is_some(),
    );
    let part = |pick: fn(&mtls::AgentCerts) -> &String| certs.as_ref().map(pick).map_or("", String::as_str);

    let owner = User::query().find_or_fail(server.user_id).await?;
    AuditRecorded::emit(
        &owner,
        "server.agent_enrolled",
        "infrastructure",
        "server",
        Some(&server.name),
        None,
    )
    .await;

    Ok(EnrollmentBundle {
        env: &env,
        unit: ssh_agent::UNIT,
        ca_cert: part(|certs| &certs.ca_cert),
        cert: part(|certs| &certs.cert),
        key: part(|certs| &certs.key),
        sha256: &release.sha256,
        agent_token: &agent_token,
    }
    .render())
}
