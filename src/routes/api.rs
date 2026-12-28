use laravel::auth::Authenticate;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::http::dto::errors::ApiError;
use crate::http::guards::{ApiGuard, require_either_scope, require_scope};
use crate::http::handlers::{agent_binaries, agent_enrollments, api, deployments, schedules, webhooks};
use crate::models::TokenScope;
use crate::routes::{deploy_limit, enrollment_limit, pairing_limit, pairing_poll_limit, webhook_limit};
use crate::services::update;

const API_VERSION: &str = "v1";

pub fn routes(route: &mut Router) {
    // `/version` predates `/v1` and stays for clients that already call it...
    route.get("/version", version);
    route.get("/v1/version", version);
    // Authenticated by the payload's signature or token rather than a session.
    route
        .post("/webhooks/github", webhooks::github)
        .middleware(webhook_limit());
    route
        .post("/webhooks/gitlab", webhooks::gitlab)
        .middleware(webhook_limit());
    route
        .post("/webhooks/gitea", webhooks::gitea)
        .middleware(webhook_limit());
    route
        .post("/webhooks/bitbucket", webhooks::bitbucket)
        .middleware(webhook_limit());

    // A host has no session: its join token, then its agent token, are the credentials.
    route
        .post("/v1/agent/enroll", agent_enrollments::store)
        .middleware(enrollment_limit());
    route
        .get("/v1/agent/binary", agent_binaries::show)
        .middleware(enrollment_limit());

    // A phone being paired has no token yet: the one-time code is the credential.
    route
        .post("/v1/pairing-tokens/exchange", api::pairing_exchanges::store)
        .middleware(pairing_limit());
    route
        .post("/v1/pairing-tokens/claim", api::pairing_claims::store)
        .middleware(pairing_limit());
    route
        .get("/v1/pairing-tokens/claim/{claim_id}", api::pairing_claims::show)
        .middleware(pairing_poll_limit());

    // Every route behind a token names the scope it needs, except `/me`. Log text in a
    // response additionally needs `logs`.
    route.middleware(Authenticate::via::<ApiGuard>()).group(|route| {
        route.get("/v1/me", api::me::show);
        route
            .get("/v1/deployments", deployments::api_list)
            .middleware(require_scope(TokenScope::Read));
        route
            .get("/v1/deployments/{deployment}", deployments::api_get)
            .middleware(require_scope(TokenScope::Read));
        route
            .post("/v1/services/{service}/deployments", deployments::api_deploy)
            .middleware(require_scope(TokenScope::Deploy))
            .middleware(deploy_limit());
        route
            .post("/v1/services/{service}/deploy", deployments::api_deploy)
            .middleware(require_scope(TokenScope::Deploy))
            .middleware(deploy_limit());
        route
            .post("/v1/deployments/{deployment}/cancel", deployments::api_cancel)
            .middleware(require_scope(TokenScope::Deploy));
        route
            .get("/v1/schedules/{schedule}", schedules::api_get)
            .middleware(require_scope(TokenScope::Read));
        route
            .post("/v1/schedules/{schedule}/run", schedules::api_run)
            .middleware(require_scope(TokenScope::Deploy));
    });
    route.middleware(Authenticate::via::<ApiGuard>()).group(resource_routes);
    route.middleware(Authenticate::via::<ApiGuard>()).group(infra_routes);
    route.middleware(Authenticate::via::<ApiGuard>()).group(mobile_routes);

    route.fallback(async || Err::<(), _>(ApiError::not_found()));
}

/// Projects and what is in them. Reading needs `read`, changing `write`, and anything that removes
/// or takes down `dangerous`.
fn resource_routes(route: &mut Router) {
    use TokenScope::{Dangerous, Deploy, Logs, Read, Write};

    route
        .get("/v1/projects", api::projects::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/projects", api::projects::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/projects/{project}", api::projects::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/projects/{project}", api::projects::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/projects/{project}", api::projects::destroy)
        .middleware(require_scope(Dangerous));

    route
        .get("/v1/projects/{project}/environments", api::environments::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/projects/{project}/environments", api::environments::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/environments/{environment}", api::environments::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/environments/{environment}", api::environments::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/environments/{environment}", api::environments::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get(
            "/v1/environments/{environment}/variables",
            api::environment_variables::show,
        )
        .middleware(require_scope(Read));
    route
        .put(
            "/v1/environments/{environment}/variables",
            api::environment_variables::replace,
        )
        .middleware(require_scope(Write));
    route
        .patch(
            "/v1/environments/{environment}/variables",
            api::environment_variables::update,
        )
        .middleware(require_scope(Write));

    route
        .get("/v1/services", api::services::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/projects/{project}/services", api::services::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/services/{service}", api::services::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/services/{service}", api::services::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/services/{service}", api::services::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/services/{service}/variables", api::service_variables::show)
        .middleware(require_scope(Read));
    route
        .put("/v1/services/{service}/variables", api::service_variables::replace)
        .middleware(require_scope(Write));
    route
        .patch("/v1/services/{service}/variables", api::service_variables::update)
        .middleware(require_scope(Write));
    route
        .post("/v1/services/{service}/restart", api::service_restarts::store)
        .middleware(require_scope(Write));
    route
        .post("/v1/services/{service}/start", api::service_starts::store)
        .middleware(require_either_scope(Write, Deploy));
    route
        .post("/v1/services/{service}/stop", api::service_stops::store)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/services/{service}/logs", api::service_logs::show)
        .middleware(require_scope(Logs));

    route
        .get("/v1/deployments/{deployment}/logs", api::deployment_logs::show)
        .middleware(require_scope(Logs));
    route
        .post(
            "/v1/deployments/{deployment}/rollback",
            api::deployment_rollbacks::store,
        )
        .middleware(require_scope(Deploy))
        .middleware(deploy_limit());

    route
        .get("/v1/services/{service}/domains", api::domains::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/services/{service}/domains", api::domains::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/domains/{domain}", api::domains::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/domains/{domain}", api::domains::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/domains/{domain}", api::domains::destroy)
        .middleware(require_scope(Dangerous));
}

/// Servers and what services are built from and backed up to.
fn infra_routes(route: &mut Router) {
    use TokenScope::{Dangerous, Deploy, Read, Write};
    route
        .get("/v1/servers", api::servers::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/servers", api::servers::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/servers/{server}", api::servers::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/servers/{server}", api::servers::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/servers/{server}", api::servers::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/servers/{server}/setup", api::server_setups::show)
        .middleware(require_scope(Read));
    route
        .post("/v1/servers/{server}/setup", api::server_setups::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/servers/{server}/docker/containers", api::server_docker::containers)
        .middleware(require_scope(Read));
    route
        .get("/v1/servers/{server}/docker/images", api::server_docker::images)
        .middleware(require_scope(Read));
    route
        .get("/v1/servers/{server}/docker/volumes", api::server_docker::volumes)
        .middleware(require_scope(Read));
    route
        .get("/v1/servers/{server}/docker/networks", api::server_docker::networks)
        .middleware(require_scope(Read));
    route
        .get("/v1/servers/{server}/swarm", api::server_swarm::show)
        .middleware(require_scope(Read));
    route
        .get("/v1/ssh-keys", api::ssh_keys::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/ssh-keys", api::ssh_keys::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/ssh-keys/{ssh_key}", api::ssh_keys::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/ssh-keys/{ssh_key}", api::ssh_keys::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/ssh-keys/{ssh_key}", api::ssh_keys::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/destinations", api::destinations::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/destinations", api::destinations::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/destinations/{destination}", api::destinations::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/destinations/{destination}", api::destinations::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/destinations/{destination}", api::destinations::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/registries", api::registries::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/registries", api::registries::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/registries/{registry}", api::registries::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/registries/{registry}", api::registries::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/registries/{registry}", api::registries::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/git-providers", api::git_providers::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/git-providers", api::git_providers::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/git-providers/{git_provider}", api::git_providers::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/git-providers/{git_provider}", api::git_providers::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/git-providers/{git_provider}", api::git_providers::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/services/{service}/mounts", api::mounts::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/services/{service}/mounts", api::mounts::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/mounts/{mount}", api::mounts::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/mounts/{mount}", api::mounts::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/mounts/{mount}", api::mounts::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/services/{service}/backups", api::backups::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/services/{service}/backups", api::backups::store)
        .middleware(require_scope(Write));
    route
        .get("/v1/backups/{backup}", api::backups::show)
        .middleware(require_scope(Read));
    route
        .patch("/v1/backups/{backup}", api::backups::update)
        .middleware(require_scope(Write));
    route
        .delete("/v1/backups/{backup}", api::backups::destroy)
        .middleware(require_scope(Dangerous));
    route
        .get("/v1/backups/{backup}/runs", api::backup_runs::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/backups/{backup}/run", api::backup_runs::store)
        .middleware(require_scope(Deploy))
        .middleware(deploy_limit());
}

/// What the mobile app needs beyond the resources.
fn mobile_routes(route: &mut Router) {
    use TokenScope::{Read, Write};

    route
        .get("/v1/workspace/avatar", api::workspace_avatars::show)
        .middleware(require_scope(Read));
    route
        .get("/v1/events", api::events::index)
        .middleware(require_scope(Read));
    route
        .get("/v1/servers/{server}/metrics", api::server_metrics::show)
        .middleware(require_scope(Read));
    route
        .get("/v1/notifications", api::notifications::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/notifications/read-all", api::notification_reads::store_all)
        .middleware(require_scope(Read));
    route
        .post("/v1/notifications/{notification}/read", api::notification_reads::store)
        .middleware(require_scope(Read));
    route
        .get("/v1/devices", api::devices::index)
        .middleware(require_scope(Read));
    route
        .post("/v1/devices", api::devices::store)
        .middleware(require_scope(Read));
    route
        .delete("/v1/devices/{device}", api::devices::destroy)
        .middleware(require_scope(Read));
    route
        .post("/v1/pairing-tokens", api::pairing_tokens::store)
        .middleware(require_scope(Write))
        .middleware(pairing_limit());
}

async fn version() -> Json<Value> {
    Json(json!({
        "version": update::current_version(),
        "api_version": API_VERSION,
        "laravel": laravel::VERSION,
    }))
}
