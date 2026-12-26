pub mod agent;
pub mod agent_commands;
pub mod agent_join_tokens;
pub mod agent_upgrades;
pub mod cleanups;
pub mod cluster_cleanups;
pub mod container_metrics;
pub mod containers;
pub mod firewall_rules;
pub mod firewalls;
pub mod package_removals;
pub mod package_runs;
pub mod packages;
pub mod reboots;
pub mod schedules;
pub mod setup;
pub mod swarm;
pub mod swarm_drain_previews;
pub mod swarm_join_tokens;
pub mod swarm_joins;
pub mod swarm_nodes;
pub mod updates;

use std::collections::HashMap;

use laravel::auth::Authenticated;
use laravel::db::{self, col};
use laravel::http::{Json, StatusCode};
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use serde_json::json;

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::connection_test::ConnectionTest;
use crate::http::dto::errors::ApiError;
use crate::http::dto::servers::{
    DeleteServer, LatestUsage, MetricsQuery, OpenTerminalInput, ServerApplication, ServerListing, StoreServer,
    TestServerInput, UpdateServer,
};
use crate::models::{
    AuditChange, Project, Resolution, Schedule, ScheduleScope, Server, ServerMetric, ServerPolicy, ServerStatus,
    ServerTransport, Service, ServiceStatus, SshKey, SshKeyPolicy, User, Workspace,
};
use crate::services::agent::{self as agent_service, AgentRegistry, history};
use crate::services::{local_server, public_ip, ssh, swarm as cluster, terminal};

/// An SSH-only server's newest sample is shown while it is this recent.
const SSH_SAMPLE_FRESH_SECONDS: u64 = 300;

pub async fn index(Authenticated(user): Authenticated<User>, registry: Inject<AgentRegistry>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    local_server::ensure(&user).await?;
    let (servers, ssh_keys, schedules) = tokio::try_join!(
        Server::query()
            .filter(crate::workspace_servers!(scope))
            .order_by(Server::id.desc())
            .get(),
        SshKey::query()
            .filter(crate::in_workspace!(SshKey, scope) & SshKey::is_local.is_null())
            .order_by(SshKey::id.desc())
            .get(),
        Schedule::query()
            .filter(crate::in_workspace!(Schedule, scope) & Schedule::scope.eq(ScheduleScope::Server))
            .order_by(Schedule::id.desc())
            .get(),
    )?;
    let servers = with_latest_metrics(&registry, servers).await?;

    Ok(inertia::render(
        "Servers",
        props! {
            servers => servers,
            sshKeys => ssh_keys,
            schedules => schedules,
        },
    ))
}

/// Metric samples charted on the server page.
const HISTORY_POINTS: u64 = 90;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    server: Server,
    Query(query): Query<MetricsQuery>,
) -> laravel::Result<Page> {
    user.authorize(ServerPolicy::view, &server).await?;

    let (services, history) = tokio::try_join!(
        Service::query()
            .filter(Service::server_id.eq(Some(server.id)))
            .order_by(Service::name.asc())
            .get(),
        history::server_history(&registry, &server, query.range, HISTORY_POINTS),
    )?;
    let project_ids: Vec<u64> = services.iter().map(|service| service.project_id).collect();
    let projects: HashMap<u64, String> = Project::query()
        .filter(Project::id.is_in(&project_ids))
        .get()
        .await?
        .into_iter()
        .map(|project| (project.id, project.name))
        .collect();
    let applications: Vec<ServerApplication> = services
        .into_iter()
        .map(|service| {
            let project = projects.get(&service.project_id).cloned();
            ServerApplication::new(service, project)
        })
        .collect();
    let can_administer = user.can(ServerPolicy::administer, &server).await?;
    let server = with_latest_metrics(&registry, [server]).await?.remove(0);

    Ok(inertia::render(
        "ServerShow",
        props! {
            server => server,
            applications => applications,
            history => history.samples,
            historyAvailable => history.available,
            range => query.range,
            canAdminister => can_administer,
        },
    ))
}

/// A connected agent's newest reading is in memory; the panel's rows stand in until it has sent one.
/// Samples from a disconnected agent are stale, so only live servers report usage. An SSH-only
/// server has no link to be live over; its samples count while the panel keeps recording them.
pub(crate) async fn with_latest_metrics(
    registry: &AgentRegistry,
    servers: impl IntoIterator<Item = Server>,
) -> laravel::Result<Vec<ServerListing>> {
    let servers: Vec<Server> = servers.into_iter().collect();
    let live: Vec<u64> = servers
        .iter()
        .filter(|server| agent_service::is_live(server))
        .map(|server| server.id)
        .collect();
    let sampled_over_ssh: Vec<u64> = servers
        .iter()
        .filter(|server| !agent_service::is_live(server))
        .map(|server| server.id)
        .collect();
    let recent = agent_service::seconds_ago(SSH_SAMPLE_FRESH_SECONDS);

    let newest = |ids: &[u64]| {
        db::table("server_metrics")
            .select([col("id").max()])
            .filter(col("server_id").is_in(ids))
            .filter(col("resolution").eq(Resolution::OneMinute))
            .group_by(["server_id"])
    };
    let mut stored: HashMap<u64, ServerMetric> = ServerMetric::query()
        .filter(
            ServerMetric::id.is_in(newest(&live))
                | (ServerMetric::id.is_in(newest(&sampled_over_ssh)) & ServerMetric::recorded_at.gt(recent)),
        )
        .get()
        .await?
        .into_iter()
        .map(|metric| (metric.server_id, metric))
        .collect();

    Ok(servers
        .into_iter()
        .map(|server| {
            // SSH samples stay in the registry after their last viewer left; only a link keeps it current.
            let live = registry
                .latest_metrics(server.id)
                .filter(|_| registry.is_connected(server.id));
            let stored = stored.remove(&server.id).map(LatestUsage::from);
            let usage = live
                .map(|live| LatestUsage::from(live).with_rates_of(stored))
                .or(stored);
            ServerListing::new(server, usage)
        })
        .collect())
}

/// A key the user may assign elsewhere; the panel's own key is never offered.
pub(crate) async fn selectable_key(user: &User, key_id: u64) -> laravel::Result<SshKey> {
    let key = SshKey::query()
        .filter(SshKey::is_local.is_null())
        .find_or_fail(key_id)
        .await?;
    user.authorize(SshKeyPolicy::view, &key).await?;

    Ok(key)
}

/// The key already assigned to the server, if it has one.
pub(crate) async fn authorized_key(user: &User, server: &Server) -> laravel::Result<Option<SshKey>> {
    let Some(key_id) = server.ssh_key_id else {
        return Ok(None);
    };
    let key = SshKey::query().find_or_fail(key_id).await?;
    user.authorize(SshKeyPolicy::connect, &key).await?;

    Ok(Some(key))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreServer>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::active(&user).await?;
    let key = selectable_key(&user, form.ssh_key_id).await?;

    let username = form.username.as_deref().unwrap_or("root");
    let mut host_fingerprint = None;
    let mut status = ServerStatus::Pending;
    let mut flash = "Server added.".to_string();

    if let Some(password) = form.bootstrap_password.as_deref() {
        match ssh::bootstrap_ssh_key(&form.host, form.port, username, password, &key.public_key).await {
            Ok(fp) => {
                host_fingerprint = Some(fp);
                status = ServerStatus::Online;
                flash = "Server added and SSH key installed.".to_string();
            }
            Err(err) => {
                flash = format!("Server added, but SSH key bootstrap failed: {err}");
            }
        }
    }

    let public_ip = public_ip::detect(&form.host, false).await.map(|ip| ip.to_string());

    create!(Server {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        public_ip: public_ip,
        proxy_acme_email: Server::usable_acme_email(&user.email),
        ssh_key_id: Some(key.id),
        name: &form.name,
        host: &form.host,
        port: form.port,
        username: username,
        host_fingerprint: host_fingerprint,
        status: status,
        agent_token: Some(agent_service::new_secret().as_str()),
        transport: ServerTransport::Auto,
    })
    .await?;

    AuditRecorded::emit(
        &user,
        "server.created",
        "infrastructure",
        "server",
        Some(&form.name),
        Some(&form.host),
    )
    .await;

    Ok(redirect!(index).with("status", flash))
}

pub async fn test_raw(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<TestServerInput>,
) -> laravel::Result<Json<ConnectionTest>> {
    let key = selectable_key(&user, form.ssh_key_id).await?;

    let username = form.username.as_deref().unwrap_or("root");
    let outcome = ssh::probe_raw_ssh(&form.host, form.port, username, &key, None)
        .await
        .map(|probe| {
            let docker = probe.docker_version.as_deref().unwrap_or("Docker not installed");
            format!("Connected via SSH ({}, {docker}).", probe.os_info)
        });

    Ok(Json(outcome.into()))
}

pub async fn test_connection(
    Authenticated(user): Authenticated<User>,
    mut server: Server,
) -> laravel::Result<Redirect> {
    user.authorize(ServerPolicy::update, &server).await?;
    local_server::repair(&mut server).await?;

    let key = authorized_key(&user, &server).await?;

    match ssh::probe_server(&server, key.as_ref()).await {
        Ok(probe) => {
            let msg = match (probe.via, probe.fallback_reason) {
                ("agent", _) => "Connected via agent.".to_string(),
                ("ssh", Some(_)) => "Connected via SSH fallback (agent unreachable).".to_string(),
                _ => "Connected via SSH.".to_string(),
            };

            update!(server {
                status: ServerStatus::Online,
                host_fingerprint: probe.host_fingerprint,
                os_info: Some(probe.os_info),
                docker_version: probe.docker_version,
                agent_version: probe.agent_version,
                last_checked_at: Some(laravel::now()),
                check_failures: 0,
            })
            .await?;

            Ok(redirect!(index).with("status", msg))
        }
        Err(err) => {
            update!(server {
                status: ServerStatus::Offline,
                last_checked_at: Some(laravel::now()),
            })
            .await?;

            Ok(redirect!(index).with("status", format!("Connection failed: {err}")))
        }
    }
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    mut server: Server,
    Valid(form): Valid<UpdateServer>,
) -> laravel::Result<Redirect> {
    user.authorize(ServerPolicy::update, &server).await?;

    // The panel owns the Host's address, and its connection until the user brings their own key.
    if server.is_local == Some(true) {
        let own_key = match form.ssh_key_id.filter(|id| Some(*id) != server.ssh_key_id) {
            Some(key_id) => Some(selectable_key(&user, key_id).await?),
            None => None,
        };
        let uses_own_key = own_key.is_some()
            || authorized_key(&user, &server)
                .await?
                .is_some_and(|key| key.is_local != Some(true));
        let username = form.username.as_deref().unwrap_or(&server.username).to_string();
        if !uses_own_key && (username != server.username || form.port != server.port) {
            laravel::validation::invalid!(ssh_key_id => "Select your own SSH key to change how the Host is reached.");
        }
        let ssh_key_id = own_key.map(|key| key.id).or(server.ssh_key_id);
        let before = server.clone();
        update!(server {
            name: &form.name,
            ssh_key_id: ssh_key_id,
            port: form.port,
            username: username,
        })
        .await?;
        AuditRecorded::emit_changed(
            &user,
            "server.updated",
            "infrastructure",
            "server",
            Some(&server.name),
            None,
            AuditChange::between(&before, &server).await,
        )
        .await;
        return Ok(redirect!(index).with("status", "Server updated."));
    }

    let Some(key_id) = form.ssh_key_id else {
        laravel::validation::invalid!(ssh_key_id => "Select an SSH key.");
    };
    let key = selectable_key(&user, key_id).await?;

    let username = form.username.as_deref().unwrap_or("root");
    let host_changed = server.host != form.host || server.port != form.port;

    let before = server.clone();
    update!(server {
        ssh_key_id: Some(key.id),
        name: &form.name,
        host: &form.host,
        port: form.port,
        username: username,
    })
    .await?;

    if host_changed {
        update!(server {
            host_fingerprint: None::<String>,
            status: ServerStatus::Pending,
        })
        .await?;
    }

    AuditRecorded::emit_changed(
        &user,
        "server.updated",
        "infrastructure",
        "server",
        Some(&form.name),
        Some(&format!("{username}@{}:{}", form.host, form.port)),
        AuditChange::between(&before, &server).await,
    )
    .await;

    Ok(redirect!(index).with("status", "Server updated."))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    server: Server,
    Query(query): Query<DeleteServer>,
    request: Request,
) -> laravel::Result<Redirect> {
    user.authorize(ServerPolicy::delete, &server).await?;
    let body: DeleteServer = request.parse()?;
    let force = query.force || body.force;
    let remove_node = query.remove_node && body.remove_node;

    // Deleting the row would cascade to its services and strand their containers.
    let services = Service::query()
        .filter(Service::server_id.eq(Some(server.id)))
        .count()
        .await?;
    if services > 0 && !force {
        let message = format!("Delete failed: {services} service(s) still run on this server. Delete them first.");
        return Ok(redirect!(index)
            .with("status", message)
            .with("blocked_server", server.id));
    }

    let mut removal = None;
    if force {
        removal = Some(match remove_node {
            true => cluster::force_remove_member(&server).await,
            false => cluster::MemberRemoval::Kept,
        });
        cluster::repoint_followers(&server).await?;
        // Unassigned rather than cascaded away: their configuration and backups outlive the host.
        Service::query()
            .filter(Service::server_id.eq(Some(server.id)))
            .update()
            .server_id(None::<u64>)
            .status(ServiceStatus::Idle)
            .container_id(None::<String>)
            .await?;
    }

    let logs = actions::log_cleanup::server(server.id).await?;
    Schedule::query()
        .filter(Schedule::server_id.eq(Some(server.id)))
        .delete()
        .await?;
    let name = server.name.clone();
    let server_id = server.id;
    server.delete().await?;
    registry.disconnect(server_id);
    actions::log_cleanup::remove(logs).await;

    let metadata = removal
        .as_ref()
        .map(|removal| json!({ "force": true, "swarm_node": removal, "unassigned_services": services }).to_string());
    AuditRecorded::emit(
        &user,
        "server.deleted",
        "infrastructure",
        "server",
        Some(&name),
        metadata.as_deref(),
    )
    .await;

    let message = match removal {
        None => "Server deleted.".to_string(),
        Some(cluster::MemberRemoval::Failed { reason }) => {
            format!("Server force removed, but its Swarm node is still listed in the cluster: {reason}")
        }
        Some(cluster::MemberRemoval::Removed) => "Server force removed, along with its Swarm node.".to_string(),
        Some(_) => "Server force removed.".to_string(),
    };

    Ok(redirect!(index).with("status", message))
}

pub async fn terminal_open(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<OpenTerminalInput>,
) -> laravel::Result<(StatusCode, Json<serde_json::Value>)> {
    user.authorize(ServerPolicy::update, &server).await?;

    // The SSH key is only the fallback transport; a live gRPC host needs none.
    authorized_key(&user, &server).await?;

    let cols = form.cols.unwrap_or(100);
    let rows = form.rows.unwrap_or(28);

    match terminal::open_session(&server, user.id, cols, rows, form.shell.as_deref()).await {
        Ok((ticket, ws_port)) => Ok((StatusCode::OK, Json(json!({ "ticket": ticket, "ws_port": ws_port })))),
        Err(err) => Err(ApiError::response(StatusCode::BAD_GATEWAY, "terminal_failed", err)),
    }
}
