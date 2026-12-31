pub mod agent;
pub mod agent_commands;
pub mod agent_join_tokens;
pub mod agent_upgrades;
pub mod cleanups;
pub mod cluster_cleanups;
pub mod container_metrics;
pub mod containers;
pub mod disk_usage;
pub mod docker;
pub mod fail2ban;
pub mod fail2ban_bans;
pub mod fail2ban_jails;
pub mod fail2ban_whitelists;
pub mod file_contents;
pub mod file_directories;
pub mod file_downloads;
pub mod file_renames;
pub mod file_uploads;
pub mod files;
pub mod firewall_rules;
pub mod firewalls;
pub mod host_log_streams;
pub mod host_log_units;
pub mod host_logs;
pub mod networks;
pub mod package_removals;
pub mod package_runs;
pub mod package_search;
pub mod packages;
pub mod process_signals;
pub mod processes;
pub mod reboots;
pub mod schedules;
pub mod setup;
pub mod swarm;
pub mod swarm_addresses;
pub mod swarm_drain_previews;
pub mod swarm_join_tokens;
pub mod swarm_joins;
pub mod swarm_nodes;
pub mod systemd_actions;
pub mod systemd_logs;
pub mod systemd_timers;
pub mod systemd_units;
pub mod updates;

use std::collections::HashMap;

use laravel::auth::Authenticated;
use laravel::db::{self, col};
use laravel::http::{Json, StatusCode};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::json;

use crate::actions;
use crate::actions::servers::Bootstrap;
pub(crate) use crate::actions::ssh_keys::{authorized_key, selectable_key};
use crate::actions::terminal_audit::{self, TerminalTarget};
use crate::http::dto::connection_test::ConnectionTest;
use crate::http::dto::errors::ApiError;
use crate::http::dto::servers::{
    DeleteServer, LatestUsage, MetricsQuery, OpenTerminalInput, ServerApplication, ServerListing, SetupSummary,
    StoreServer, TestServerInput, UpdateServer,
};
use crate::models::{
    Project, Resolution, Schedule, ScheduleScope, Server, ServerMetric, ServerPolicy, ServerSetup, Service, SshKey,
    User, Workspace,
};
use crate::services::agent::{self as agent_service, AgentRegistry, history};
use crate::services::{log_files, server, ssh, swarm as cluster, terminal};

/// An SSH-only server's newest sample is shown while it is this recent.
const SSH_SAMPLE_FRESH_SECONDS: u64 = 300;

pub async fn index(Authenticated(user): Authenticated<User>, registry: Inject<AgentRegistry>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    server::local::ensure(&user).await?;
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
    let mut servers = with_latest_metrics(&registry, servers).await?;
    attach_latest_setups(&mut servers).await?;
    attach_service_counts(&mut servers).await?;

    Ok(inertia::render(
        "Servers",
        props! {
            servers => servers,
            sshKeys => ssh_keys,
            schedules => log_files::embed_each(&schedules, "last_output", |s| s.log_path.as_deref()).await,
        },
    ))
}

async fn attach_latest_setups(servers: &mut [ServerListing]) -> laravel::Result<()> {
    let ids: Vec<u64> = servers.iter().map(|listing| listing.server.id).collect();
    let newest = db::table("server_setups")
        .select([col("id").max()])
        .filter(col("server_id").is_in(&ids))
        .group_by(["server_id"]);
    let mut latest: HashMap<u64, ServerSetup> = ServerSetup::query()
        .filter(ServerSetup::id.is_in(newest))
        .get()
        .await?
        .into_iter()
        .map(|setup| (setup.server_id, setup))
        .collect();
    for listing in servers {
        listing.latest_setup = latest.remove(&listing.server.id).map(SetupSummary::from);
    }
    Ok(())
}

async fn attach_service_counts(servers: &mut [ServerListing]) -> laravel::Result<()> {
    let ids: Vec<Option<u64>> = servers.iter().map(|listing| Some(listing.server.id)).collect();
    let mut counts: HashMap<u64, usize> = HashMap::new();
    for service in Service::query().filter(Service::server_id.is_in(ids)).get().await? {
        if let Some(server_id) = service.server_id {
            *counts.entry(server_id).or_default() += 1;
        }
    }
    for listing in servers {
        listing.service_count = Some(counts.get(&listing.server.id).copied().unwrap_or(0));
    }
    Ok(())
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

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreServer>,
) -> laravel::Result<Redirect> {
    let flash = match actions::servers::create(&user, &form).await?.bootstrap {
        Bootstrap::NotRequested => "Server added.".to_string(),
        Bootstrap::Installed => "Server added and SSH key installed.".to_string(),
        Bootstrap::Failed(err) => format!("Server added, but SSH key bootstrap failed: {err}"),
    };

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

pub async fn test_connection(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Redirect> {
    let message = match actions::servers::check(&user, server).await? {
        Ok(message) => message,
        Err(err) => format!("Connection failed: {err}"),
    };

    Ok(redirect!(index).with("status", message))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<UpdateServer>,
) -> laravel::Result<Redirect> {
    actions::servers::update(&user, server, &form).await?;

    Ok(redirect!(index).with("status", "Server updated."))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    server: Server,
    Query(query): Query<DeleteServer>,
    request: Request,
) -> laravel::Result<Redirect> {
    let body: DeleteServer = request.parse()?;
    let force = query.force || body.force;
    let remove_node = query.remove_node && body.remove_node;
    let server_id = server.id;

    let deleted = match actions::servers::delete(&user, &registry, server, force, remove_node).await? {
        Ok(deleted) => deleted,
        Err(conflict) => {
            return Ok(redirect!(index)
                .with("status", format!("Delete failed: {conflict}"))
                .with("blocked_server", server_id));
        }
    };

    let mut message = match deleted.removal {
        None => "Server deleted.".to_string(),
        Some(cluster::MemberRemoval::Failed { reason }) => {
            format!("Server force removed, but its Swarm node is still listed in the cluster: {reason}")
        }
        Some(cluster::MemberRemoval::Removed) => "Server force removed, along with its Swarm node.".to_string(),
        Some(_) => "Server force removed.".to_string(),
    };
    if let Some(warning) = deleted.agent_warning {
        message = format!("{message} {warning}");
    }

    Ok(redirect!(index).with("status", message))
}

pub async fn terminal_open(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<OpenTerminalInput>,
) -> laravel::Result<(StatusCode, Json<serde_json::Value>)> {
    // A host shell is root on the machine, so it takes whoever manages the server, not any member.
    user.authorize(ServerPolicy::administer, &server).await?;

    // The SSH key is only the fallback transport; a live agent host needs none.
    authorized_key(&user, &server).await?;

    let cols = form.cols.unwrap_or(100);
    let rows = form.rows.unwrap_or(28);

    let opened = terminal::open_session(&server, user.id, cols, rows, form.shell.as_deref()).await;
    let error = opened.as_ref().err().map(String::as_str);
    terminal_audit::record(&user, &server, TerminalTarget::Host, error).await;

    match opened {
        Ok((ticket, ws_port)) => {
            let transport = terminal::transport_of(&ticket);
            let body = json!({ "ticket": ticket, "ws_port": ws_port, "transport": transport });
            Ok((StatusCode::OK, Json(body)))
        }
        Err(err) => Err(ApiError::response(StatusCode::BAD_GATEWAY, "terminal_failed", err)),
    }
}
