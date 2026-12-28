use laravel::time::Timestamp;
use laravel::validation::Sometimes;
use serde::Serialize;

use crate::actions::servers::Bootstrap;
use crate::http::dto::servers::UpdateServer;
use crate::models::{AgentStatus, ProxyStatus, Server, ServerSetup, ServerSetupStatus, ServerStatus};

#[laravel::input]
#[validate(authenticated)]
pub struct PatchServer {
    #[validate(required, max_length(120))]
    pub name: Sometimes<String>,
    #[validate(required, max_length(255))]
    pub host: Sometimes<String>,
    pub port: Sometimes<i32>,
    pub username: Sometimes<String>,
    pub ssh_key_id: Sometimes<u64>,
}

impl PatchServer {
    /// The whole definition after this patch: what it leaves out keeps the stored value.
    pub fn onto(self, server: &Server) -> UpdateServer {
        UpdateServer {
            name: self.name.present().unwrap_or(&server.name).clone(),
            host: self.host.present().unwrap_or(&server.host).clone(),
            port: self.port.present().copied().unwrap_or(server.port),
            username: Some(self.username.present().unwrap_or(&server.username).clone()),
            ssh_key_id: self.ssh_key_id.present().copied().or(server.ssh_key_id),
        }
    }
}

#[derive(Serialize)]
pub struct ServerResource {
    pub id: u64,
    pub config: ServerConfig,
    pub runtime: ServerRuntime,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Serialize)]
pub struct ServerConfig {
    pub name: String,
    pub host: String,
    pub port: i32,
    pub username: String,
    pub ssh_key_id: Option<u64>,
}

#[derive(Serialize)]
pub struct ServerRuntime {
    pub status: ServerStatus,
    /// The panel's own host, which cannot be deleted.
    pub is_local: bool,
    pub public_ip: Option<String>,
    pub host_fingerprint: Option<String>,
    pub os_info: Option<String>,
    pub docker_version: Option<String>,
    pub agent_status: AgentStatus,
    pub agent_version: Option<String>,
    pub proxy_status: ProxyStatus,
    pub swarm_state: Option<String>,
    pub swarm_role: Option<String>,
    pub last_checked_at: Option<Timestamp>,
}

impl From<Server> for ServerResource {
    fn from(server: Server) -> Self {
        let status = server.shown_status();
        Self {
            id: server.id,
            config: ServerConfig {
                name: server.name,
                host: server.host,
                port: server.port,
                username: server.username,
                ssh_key_id: server.ssh_key_id,
            },
            runtime: ServerRuntime {
                status,
                is_local: server.is_local == Some(true),
                public_ip: server.public_ip,
                host_fingerprint: server.host_fingerprint,
                os_info: server.os_info,
                docker_version: server.docker_version,
                agent_status: server.agent_status,
                agent_version: server.agent_version,
                proxy_status: server.proxy_status,
                swarm_state: server.swarm_state,
                swarm_role: server.swarm_role,
                last_checked_at: server.last_checked_at,
            },
            created_at: server.created_at,
            updated_at: server.updated_at,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootstrapOutcome {
    NotRequested,
    Installed,
    Failed,
}

#[derive(Serialize)]
pub struct CreatedServerResource {
    #[serde(flatten)]
    pub server: ServerResource,
    pub bootstrap: BootstrapOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bootstrap_error: Option<String>,
}

impl CreatedServerResource {
    pub fn new(server: Server, bootstrap: Bootstrap) -> Self {
        let (bootstrap, bootstrap_error) = match bootstrap {
            Bootstrap::NotRequested => (BootstrapOutcome::NotRequested, None),
            Bootstrap::Installed => (BootstrapOutcome::Installed, None),
            Bootstrap::Failed(error) => (BootstrapOutcome::Failed, Some(error)),
        };
        Self {
            server: server.into(),
            bootstrap,
            bootstrap_error,
        }
    }
}

#[derive(Serialize)]
pub struct ServerSetupResource {
    pub id: u64,
    pub server_id: u64,
    pub status: ServerSetupStatus,
    pub message: Option<String>,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<ServerSetup> for ServerSetupResource {
    fn from(setup: ServerSetup) -> Self {
        Self {
            id: setup.id,
            server_id: setup.server_id,
            status: setup.status,
            message: setup.message,
            finished_at: setup.finished_at,
            created_at: setup.created_at,
            updated_at: setup.updated_at,
        }
    }
}
