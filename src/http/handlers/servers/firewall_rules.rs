use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::firewalls::{FirewallChanged, change};
use crate::http::dto::firewall::{RemoveFirewallRule, StoreFirewallRule};
use crate::models::{Server, ServerPolicy, User};
use crate::services::firewall::control::Operation;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<StoreFirewallRule>,
) -> laravel::Result<Json<FirewallChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let operation = Operation::Add(form.spec()?);
    change(
        user,
        server,
        operation,
        form.acknowledge_restricted_ssh,
        "server.firewall_rule_added",
    )
    .await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, fingerprint)): Path<(u64, String)>,
    Query(query): Query<RemoveFirewallRule>,
) -> laravel::Result<Json<FirewallChanged>> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::administer, &server).await?;

    change(
        user,
        server,
        Operation::Remove { fingerprint },
        query.acknowledge_restricted_ssh.unwrap_or(false),
        "server.firewall_rule_deleted",
    )
    .await
}
