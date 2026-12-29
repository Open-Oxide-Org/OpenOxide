use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::model::update;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::events::AuditRecorded;
use crate::http::dto::servers::MetricsQuery;
use crate::http::handlers::servers;
use crate::models::{AgentStatus, Server, ServerPolicy, SshKey, SshKeyPolicy, User};
use crate::services::agent::releases_summary;
use crate::services::agent::{self, AgentRegistry, history};
use crate::services::ssh_agent;

const HISTORY_POINTS: u64 = 60;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    server: Server,
    Query(query): Query<MetricsQuery>,
) -> laravel::Result<Json<Value>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let history = history::server_history(&registry, &server, query.range, HISTORY_POINTS).await?;

    let live = registry.latest_metrics(server.id);
    let latest = match (&live, history.samples.last()) {
        (Some(metrics), _) => Some(serde_json::to_value(metrics)?),
        (None, Some(row)) => Some(serde_json::to_value(row)?),
        (None, None) => None,
    };
    let latest_release = match &server.agent_arch {
        Some(arch) => releases_summary(arch, server.agent_version.as_deref()).await?,
        None => None,
    };

    Ok(Json(json!({
        "status": server.agent_status,
        "live": agent::is_live(&server),
        "version": server.agent_version,
        "error": server.agent_error,
        "latest_version": latest_release,
        "arch": server.agent_arch,
        "connected_at": server.agent_connected_at,
        "last_heartbeat_at": server.last_heartbeat_at,
        "metrics": latest,
        "history": history.samples,
        "history_available": history.available,
    })))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    mut server: Server,
) -> laravel::Result<Redirect> {
    user.authorize(ServerPolicy::update, &server).await?;

    let key = match server.ssh_key_id {
        Some(key_id) => {
            let key = SshKey::query().find_or_fail(key_id).await?;
            user.authorize(SshKeyPolicy::view, &key).await?;
            Some(key)
        }
        None => None,
    };

    let secret = agent::new_secret();
    update!(server {
        agent_status: AgentStatus::Disconnected,
        agent_connected_at: None::<laravel::time::Timestamp>,
        agent_version: None::<String>,
        agent_token: Some(secret.as_str()),
        agent_endpoint_id: None::<String>,
    })
    .await?;
    registry.disconnect(server.id);

    let mut note = "Agent disabled.".to_string();
    if let Some(key) = key {
        let removal = async {
            let session = ssh_agent::connect(&server, &key).await?;
            ssh_agent::uninstall(&session, &server).await
        };
        if let Err(error) = removal.await {
            note = format!("Agent disabled in the panel, but removing the service failed: {error}");
        }
    }

    AuditRecorded::emit(
        &user,
        "server.agent_removed",
        "infrastructure",
        "server",
        Some(&server.name),
        None,
    )
    .await;

    Ok(redirect!(servers::index).with("status", note))
}
