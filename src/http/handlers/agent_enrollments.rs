//! Unauthenticated by session: the join token in the body is the credential.

use agent_proto::EndpointId;
use laravel::http::StatusCode;
use laravel::model::update;
use laravel::prelude::*;

use crate::events::AuditRecorded;
use crate::http::dto::agent_enrollment::{EnrollAgent, EnrollmentBundle};
use crate::http::dto::errors::ApiError;
use crate::models::{AgentStatus, Server, User};
use crate::services::agent::{self, AgentRegistry, enrollment, identity, releases};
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
    let endpoint_id: EndpointId = input
        .endpoint_id
        .trim()
        .parse()
        .map_err(|_| unavailable("`endpoint_id` is not what `openoxide-host identity` prints."))?;
    let arch = input.arch.as_str();
    let root = std::env::current_dir()?;
    releases::publish_staged(&root, arch).await?;
    let release = releases::latest_for(arch)
        .await?
        .ok_or_else(|| unavailable(format!("No openoxide-host build is published for {arch}.")))?;
    let panel = identity::panel_env(&server)
        .await
        .map_err(unavailable)?
        .ok_or_else(|| unavailable("The panel does not listen for hosts; set OPENOXIDE_IROH_BIND."))?;
    if !enrollment::consume(&token).await? {
        return Err(refused());
    }

    // A fresh secret and key: whatever host held the old ones is no longer this server.
    let secret = agent::new_secret();
    update!(server {
        agent_token: Some(secret.as_str()),
        agent_status: AgentStatus::Disconnected,
        agent_held_version: None::<String>,
    })
    .await?;
    agent::pair(&mut server, &endpoint_id.to_string()).await?;
    registry.disconnect(server.id);

    let agent_token = agent::bearer_token(&server).ok_or_else(|| unavailable("The server has no agent token."))?;
    let allow_shell = laravel::config().section::<crate::config::agent::Agent>().allow_shell;
    let env = ssh_agent::host_env_file(&agent_token, Some(&panel), allow_shell);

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
        sha256: &release.sha256,
        agent_token: &agent_token,
    }
    .render())
}
