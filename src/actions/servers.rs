//! Server operations shared by the dashboard and the API, each authorized and audited here.

use std::fmt;

use laravel::db;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use serde_json::json;

use crate::actions::ssh_keys::{authorized_key, selectable_key};
use crate::actions::{log_cleanup, server_leases, wireguard};
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::servers::{StoreServer, UpdateServer};
use crate::jobs::SetupServer;
use crate::jobs::setup_server::expire_stale_setups;
use crate::models::{
    AuditChange, Schedule, Scope, Server, ServerPolicy, ServerSetup, ServerStatus, ServerTransport, Service,
    ServiceStatus, SshKey, SshKeyPolicy, User, Workspace,
};
use crate::services::agent::{self as agent_service, AgentRegistry};
use crate::services::{agent_removal, server as hosts, ssh, swarm as cluster};

/// Why an operation was refused without changing anything. Converts into a 409.
#[derive(Debug)]
pub struct Conflict {
    pub code: &'static str,
    pub message: String,
}

impl Conflict {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<Conflict> for laravel::Error {
    fn from(conflict: Conflict) -> Self {
        ApiError::response(StatusCode::CONFLICT, conflict.code, conflict.message)
    }
}

/// The server, if `actor` may attach it to a resource of `workspace_id`: one of that workspace's,
/// or their own local server. A resource in no workspace belongs to the active one.
pub async fn find_usable(actor: &User, workspace_id: Option<u64>, server_id: u64) -> laravel::Result<Option<Server>> {
    let active = Workspace::active(actor).await?;
    let scope = match workspace_id.filter(|id| *id != active.id()) {
        None => active.scope(),
        Some(id) => {
            let Some(workspace) = Workspace::find(id).await? else {
                return Ok(None);
            };
            if workspace.role_of(actor.id).await?.is_none() {
                return Ok(None);
            }
            let adopts = workspace.is_personal && workspace.owner_id == actor.id;
            Scope {
                workspace_id: id,
                orphan_owner: if adopts { actor.id } else { 0 },
                viewer: actor.id,
            }
        }
    };

    Server::query()
        .filter(Server::id.eq(server_id) & crate::workspace_servers!(scope))
        .first()
        .await
}

/// Rejects a `server_id` input that [`find_usable`] would not return.
pub async fn ensure_usable(actor: &User, workspace_id: Option<u64>, server_id: Option<u64>) -> laravel::Result<()> {
    let Some(id) = server_id else {
        return Ok(());
    };
    if find_usable(actor, workspace_id, id).await?.is_none() {
        laravel::validation::invalid!(server_id => "Selected server was not found.");
    }

    Ok(())
}

/// What became of the SSH key installation a new server was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bootstrap {
    NotRequested,
    Installed,
    Failed(String),
}

pub struct Created {
    pub server: Server,
    pub bootstrap: Bootstrap,
}

pub async fn create(user: &User, form: &StoreServer) -> laravel::Result<Created> {
    let workspace = Workspace::active(user).await?;
    let key = selectable_key(user, form.ssh_key_id).await?;

    let username = form.username.as_deref().unwrap_or("root");
    let mut host_fingerprint = None;
    let mut status = ServerStatus::Pending;
    let mut bootstrap = Bootstrap::NotRequested;

    if let Some(password) = form.bootstrap_password.as_deref() {
        match ssh::bootstrap_ssh_key(&form.host, form.port, username, password, &key.public_key).await {
            Ok(fp) => {
                host_fingerprint = Some(fp);
                status = ServerStatus::Online;
                bootstrap = Bootstrap::Installed;
            }
            Err(err) => bootstrap = Bootstrap::Failed(err.to_string()),
        }
    }

    let public_ip = hosts::public_ip::detect(&form.host, false)
        .await
        .map(|ip| ip.to_string());

    let server = create!(Server {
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
        user,
        "server.created",
        "infrastructure",
        "server",
        Some(&form.name),
        Some(&form.host),
    )
    .await;

    Ok(Created { server, bootstrap })
}

pub async fn update(user: &User, mut server: Server, form: &UpdateServer) -> laravel::Result<Server> {
    user.authorize(ServerPolicy::update, &server).await?;

    // The panel owns the Host's address, and its connection until the user brings their own key.
    if server.is_local == Some(true) {
        let own_key = match form.ssh_key_id.filter(|id| Some(*id) != server.ssh_key_id) {
            Some(key_id) => Some(selectable_key(user, key_id).await?),
            None => None,
        };
        let uses_own_key = own_key.is_some()
            || authorized_key(user, &server)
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
            user,
            "server.updated",
            "infrastructure",
            "server",
            Some(&server.name),
            None,
            AuditChange::between(&before, &server).await,
        )
        .await;
        return Ok(server);
    }

    let Some(key_id) = form.ssh_key_id else {
        laravel::validation::invalid!(ssh_key_id => "Select an SSH key.");
    };
    let key = selectable_key(user, key_id).await?;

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
        user,
        "server.updated",
        "infrastructure",
        "server",
        Some(&form.name),
        Some(&format!("{username}@{}:{}", form.host, form.port)),
        AuditChange::between(&before, &server).await,
    )
    .await;

    Ok(server)
}

/// Queues a setup run, or returns the one already in progress.
pub async fn start_setup(user: &User, mut server: Server) -> laravel::Result<ServerSetup> {
    user.authorize(ServerPolicy::update, &server).await?;
    hosts::local::repair(&mut server).await?;

    let Some(key_id) = server.ssh_key_id else {
        return Err(Conflict::new("ssh_key_missing", "Server has no SSH key assigned.").into());
    };
    let key = SshKey::query().find_or_fail(key_id).await?;
    user.authorize(SshKeyPolicy::view, &key).await?;
    agent_service::ensure_token(&mut server).await?;

    let (server_id, user_id) = (server.id, user.id);
    db::transaction_with_attempts(3, async |_| {
        // Writing first serializes concurrent requests on both SQLite and Postgres...
        update!(Server::query().filter(Server::id.eq(server_id)) {
            updated_at: laravel::now(),
        })
        .await?;
        expire_stale_setups().await?;

        let active = ServerSetup::query()
            .filter(ServerSetup::server_id.eq(server_id))
            .order_by(ServerSetup::id.desc())
            .first()
            .await?
            .filter(|setup| !setup.status.is_finished());
        if let Some(setup) = active {
            return Ok(setup);
        }
        if server_leases::is_held(&Server::query().find_or_fail(server_id).await?) {
            return Err(Conflict::new("server_busy", "Another operation is running on this server.").into());
        }

        let setup = create!(ServerSetup {
            server_id: server_id,
            user_id: user_id,
        })
        .await?;
        SetupServer { setup_id: setup.id }.dispatch().await?;

        Ok(setup)
    })
    .await
}

/// Probes the server and records the outcome. `Err` is why it could not be reached.
pub async fn check(user: &User, mut server: Server) -> laravel::Result<Result<String, String>> {
    user.authorize(ServerPolicy::update, &server).await?;
    hosts::local::repair(&mut server).await?;

    let key = authorized_key(user, &server).await?;

    match ssh::probe_server(&server, key.as_ref()).await {
        Ok(probe) => {
            let msg = match (probe.via, probe.fallback_reason) {
                ("agent", _) => "Connected via agent.",
                ("ssh", Some(_)) => "Connected via SSH fallback (agent unreachable).",
                _ => "Connected via SSH.",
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

            Ok(Ok(msg.to_string()))
        }
        Err(err) => {
            update!(server {
                status: ServerStatus::Offline,
                last_checked_at: Some(laravel::now()),
            })
            .await?;

            Ok(Err(err.to_string()))
        }
    }
}

pub struct Deleted {
    /// What happened to the Swarm node; only a forced removal has one.
    pub removal: Option<cluster::MemberRemoval>,
    pub agent_warning: Option<String>,
}

/// `force` unassigns the server's services instead of refusing; `remove_node` also drops its
/// Swarm node.
pub async fn delete(
    user: &User,
    registry: &AgentRegistry,
    server: Server,
    force: bool,
    remove_node: bool,
) -> laravel::Result<Result<Deleted, Conflict>> {
    user.authorize(ServerPolicy::delete, &server).await?;

    // Deleting the row would cascade to its services and strand their containers.
    let services = Service::query()
        .filter(Service::server_id.eq(Some(server.id)))
        .count()
        .await?;
    if services > 0 && !force {
        return Ok(Err(Conflict::new(
            "server_has_services",
            format!("{services} service(s) still run on this server. Delete them first."),
        )));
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

    let logs = log_cleanup::server(server.id).await?;
    Schedule::query()
        .filter(Schedule::server_id.eq(Some(server.id)))
        .delete()
        .await?;
    // Before the agent goes: the other hosts have to drop this one, which no cascade tells them.
    // A host that is down would only make each remote step wait to fail.
    let reachable = server.status != ServerStatus::Offline || agent_service::is_live(&server);
    wireguard::forget_server(&server, reachable).await?;
    let name = server.name.clone();
    let server_id = server.id;
    let cleanup = agent_removal::uninstall(&server, reachable, authorized_key(user, &server).await).await;
    server.delete().await?;
    registry.disconnect(server_id);
    log_cleanup::remove(logs).await;

    let mut metadata = json!({ "agent_cleanup": cleanup.to_string() });
    if let Some(removal) = &removal {
        metadata["force"] = json!(true);
        metadata["swarm_node"] = json!(removal);
        metadata["unassigned_services"] = json!(services);
    }
    AuditRecorded::emit(
        user,
        "server.deleted",
        "infrastructure",
        "server",
        Some(&name),
        Some(&metadata.to_string()),
    )
    .await;

    Ok(Ok(Deleted {
        agent_warning: cleanup.warning().map(|warning| warning.to_string()),
        removal,
    }))
}
