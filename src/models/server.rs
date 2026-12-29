use laravel::auth::policy;
use laravel::crypt::Encrypted;
use laravel::model::{BelongsTo, HasMany, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{ServerMetric, Service, SshKey, SwarmAddressSource, User, Workspace, WorkspaceRole, can_use};
use crate::services::swarm;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ServerStatus {
    Pending,
    Online,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ServerTransport {
    Auto,
    Agent,
    Ssh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Connected,
    Disconnected,
    Updating,
    Unreachable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ProxyStatus {
    NotInstalled,
    Running,
    Stopped,
    Error,
}

/// How the server's Traefik runs: a plain container, or a service of the Swarm the server manages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    Container,
    SwarmService,
}

#[model]
pub struct Server {
    pub id: u64,
    pub user_id: u64,
    pub workspace_id: Option<u64>,
    pub is_local: Option<bool>,
    pub ssh_key_id: Option<u64>,
    pub name: String,
    pub host: String,
    #[default]
    pub port: i32,
    #[default]
    pub username: String,
    pub host_fingerprint: Option<String>,
    #[default]
    pub status: ServerStatus,
    pub docker_version: Option<String>,
    pub os_info: Option<String>,
    pub agent_url: Option<String>,
    #[default]
    pub agent_protocol: String,
    #[serde(skip)]
    pub agent_token: Option<Encrypted<String>>,
    #[serde(skip)]
    pub agent_endpoint_id: Option<String>,
    pub agent_version: Option<String>,
    #[default]
    pub transport: ServerTransport,
    #[default]
    pub agent_status: AgentStatus,
    pub agent_connected_at: Option<Timestamp>,
    pub last_heartbeat_at: Option<Timestamp>,
    pub agent_arch: Option<String>,
    pub agent_sha256: Option<String>,
    pub agent_desired_version: Option<String>,
    /// A release that was rolled back on this server; automatic updates skip it.
    pub agent_held_version: Option<String>,
    #[serde(skip)]
    pub agent_instance_id: Option<String>,
    pub stale_alerted_at: Option<Timestamp>,
    /// Why the host is not connected (last recovery failure), shown next to the status badge.
    pub agent_error: Option<String>,
    /// Opts the server out of restarting or reinstalling a lost agent over SSH.
    #[default]
    pub agent_auto_heal_disabled: bool,
    #[serde(skip)]
    pub last_agent_heal_at: Option<Timestamp>,
    /// Public IPv4 domains must point at; detected automatically and never a private or loopback address.
    pub public_ip: Option<String>,
    #[serde(skip)]
    pub operation_owner: Option<String>,
    #[serde(skip)]
    pub operation_lease_until: Option<Timestamp>,
    #[default]
    #[serde(skip)]
    pub recovery_attempts: i32,
    #[serde(skip)]
    pub next_recovery_at: Option<Timestamp>,
    pub last_checked_at: Option<Timestamp>,
    /// Consecutive failed health probes.
    #[default]
    #[serde(skip)]
    pub check_failures: i32,
    #[default]
    pub proxy_status: ProxyStatus,
    pub proxy_acme_email: Option<String>,
    #[default]
    pub proxy_https_enabled: bool,
    #[default]
    pub proxy_http_redirect: bool,
    pub proxy_config_yml: Option<String>,
    pub proxy_last_checked_at: Option<Timestamp>,
    #[default]
    pub proxy_mode: String,
    /// Cached daemon state: `active`, `inactive`, `pending`, `locked` or `error`.
    pub swarm_state: Option<String>,
    /// `manager` or `worker`.
    pub swarm_role: Option<String>,
    /// Links this panel server to its Swarm node.
    pub swarm_node_id: Option<String>,
    pub swarm_cluster_id: Option<String>,
    /// The panel server that runs cluster commands for this node; a manager points at itself.
    pub swarm_manager_server_id: Option<u64>,
    pub swarm_checked_at: Option<Timestamp>,
    #[default]
    pub swarm_address_source: SwarmAddressSource,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub user: BelongsTo<User>,
    #[belongs_to]
    pub ssh_key: BelongsTo<Option<SshKey>>,
    #[has_many]
    pub services: HasMany<Service>,
    #[has_many]
    pub metrics: HasMany<ServerMetric>,
}

impl Server {
    pub fn agent_online(&self) -> bool {
        self.agent_status == AgentStatus::Connected
    }

    /// What people are shown. `status` also covers SSH, which may still reach a host whose agent is
    /// gone; a server that relies on an agent reads as offline until it is back.
    pub fn shown_status(&self) -> ServerStatus {
        let agent_lost = self.transport != ServerTransport::Ssh
            && self.agent_version.is_some()
            && matches!(self.agent_status, AgentStatus::Disconnected | AgentStatus::Unreachable);
        if agent_lost && self.status == ServerStatus::Online {
            ServerStatus::Offline
        } else {
            self.status
        }
    }

    /// Privileged commands over SSH go through `sudo -n` for every other login.
    pub fn needs_sudo(&self) -> bool {
        self.username != "root"
    }

    /// An address Let's Encrypt can be given: trimmed, with a dotted domain.
    pub fn usable_acme_email(email: &str) -> Option<String> {
        let email = email.trim();
        let (local, domain) = email.split_once('@')?;
        let usable =
            !local.is_empty() && domain.contains('.') && !domain.contains('@') && !email.contains(char::is_whitespace);
        usable.then(|| email.to_string())
    }

    /// The Let's Encrypt contact: the chosen one, else the login email of the server's owner.
    pub async fn acme_contact(&self, chosen: Option<&str>) -> laravel::Result<Option<String>> {
        if let Some(email) = chosen.map(str::trim).filter(|email| !email.is_empty()) {
            return Ok(Some(email.to_string()));
        }
        let owner = User::find(self.user_id).await?;
        Ok(owner.and_then(|owner| Self::usable_acme_email(&owner.email)))
    }

    pub fn swarm_manager(&self) -> bool {
        self.swarm_role.as_deref() == Some("manager")
    }

    /// In a Swarm without managing it.
    pub fn swarm_worker(&self) -> bool {
        self.swarm_role.is_some() && !self.swarm_manager()
    }

    /// Whether Traefik reads Swarm services too: on every manager, and wherever it runs as a Swarm service.
    pub fn traefik_swarm_provider(&self) -> bool {
        self.swarm_manager() || self.proxy_runtime() == ProxyMode::SwarmService
    }

    pub fn proxy_runtime(&self) -> ProxyMode {
        match self.proxy_mode.as_str() {
            "swarm_service" => ProxyMode::SwarmService,
            _ => ProxyMode::Container,
        }
    }

    /// Whether the two servers may run each other's cluster commands: the same workspace, or the same
    /// owner when either sits outside any workspace or is the panel's own host.
    pub fn shares_access_with(&self, other: &Server) -> bool {
        let same_workspace = self.workspace_id.is_some() && self.workspace_id == other.workspace_id;
        let unbound = |server: &Server| server.workspace_id.is_none() || server.is_local == Some(true);
        same_workspace || (self.user_id == other.user_id && (unbound(self) || unbound(other)))
    }

    /// Every server this one shares access with, itself included.
    pub async fn accessible_peers(&self) -> laravel::Result<Vec<Server>> {
        let peers = Server::query()
            .filter(Server::user_id.eq(self.user_id) | Server::workspace_id.eq(self.workspace_id))
            .get()
            .await?;
        Ok(peers.into_iter().filter(|peer| self.shares_access_with(peer)).collect())
    }

    /// The server that runs cluster commands for this one, from stored state only: itself when it is
    /// a manager (or in no Swarm), else the preferred manager of its cluster. Failing closed beats
    /// sending `stack deploy` to a worker. `services::swarm::control` also checks that it answers.
    pub async fn control_server(&self) -> Result<Server, String> {
        if self.swarm_manager() || self.swarm_role.is_none() {
            return Ok(self.clone());
        }
        let managers = swarm::managers_of(self).await.map_err(|error| error.to_string())?;
        let total = managers.total;
        managers
            .candidates
            .into_iter()
            .next()
            .ok_or_else(|| swarm::no_manager_message(self, total))
    }
}

pub struct ServerPolicy;

#[policy]
impl ServerPolicy {
    pub fn view(user: &User, server: &Server) -> bool {
        can_use(user, server.user_id, server.workspace_id)
    }

    pub fn update(user: &User, server: &Server) -> bool {
        can_use(user, server.user_id, server.workspace_id)
    }

    /// Controls that can cut a host off, such as its firewall: whoever manages the server's
    /// workspace. A server outside any workspace answers to its owner.
    pub async fn administer(user: &User, server: &Server) -> laravel::Result<bool> {
        if !can_use(user, server.user_id, server.workspace_id) {
            return Ok(false);
        }
        let Some(workspace_id) = server.workspace_id else {
            return Ok(true);
        };
        let Some(workspace) = Workspace::find(workspace_id).await? else {
            return Ok(false);
        };
        Ok(workspace.role_of(user.id).await?.is_some_and(WorkspaceRole::can_manage))
    }

    pub fn delete(user: &User, server: &Server) -> bool {
        can_use(user, server.user_id, server.workspace_id) && server.is_local != Some(true)
    }
}
