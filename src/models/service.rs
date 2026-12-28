use laravel::auth::policy;
use laravel::crypt::Encrypted;
use laravel::db::Json;
use laravel::model::{BelongsTo, HasMany, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{
    Deployment, Project, Schedule, Server, ServiceBackup, ServiceDomain, ServiceMount, ServicePatch, ServicePort,
    ServiceRedirect, SwarmSnapshot, User, can_use,
};
use crate::services::deploy::swarm::SwarmSettings;
use crate::services::deploy::swarm::settings::MAX_DATABASE_REPLICAS;
use crate::services::deploy::takes_patches;
use crate::services::swarm::PlacementTarget;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    App,
    Compose,
    Database,
}

/// Where a service's workload runs: as containers on one host, or as a Docker Swarm service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "lowercase")]
pub enum DeployMode {
    #[default]
    Standalone,
    Swarm,
}

/// Which cluster node a Swarm service may run on. Unset follows the chosen server's role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "lowercase")]
pub enum SwarmTarget {
    /// Only the node of the service's own server.
    Pinned,
    /// Wherever the scheduler puts it.
    Anywhere,
}

impl SwarmTarget {
    /// Choosing a worker means that worker; choosing a manager leaves it to the scheduler.
    pub fn default_for(server: &Server) -> Self {
        if server.swarm_worker() {
            Self::Pinned
        } else {
            Self::Anywhere
        }
    }

    /// The route target for a service on `server`; pinning needs the server's node id.
    pub fn placement(self, server: &Server) -> Result<PlacementTarget, String> {
        match self {
            Self::Pinned => PlacementTarget::node(server),
            Self::Anywhere => Ok(PlacementTarget::Anywhere),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    Idle,
    Building,
    Running,
    Failed,
    Stopped,
}

#[model]
pub struct Service {
    pub id: u64,
    pub project_id: u64,
    pub environment_id: Option<u64>,
    pub server_id: Option<u64>,
    pub name: String,
    pub description: Option<String>,
    #[default]
    pub kind: ServiceKind,
    pub image: Option<String>,
    pub repo_url: Option<String>,
    #[default]
    pub branch: String,
    pub dockerfile_path: Option<String>,
    pub compose_yaml: Option<String>,
    pub compose_type: Option<String>,
    pub template_id: Option<String>,
    pub template_logo: Option<String>,
    pub cpu_limit: Option<String>,
    pub memory_limit: Option<String>,
    pub db_kind: Option<String>,
    pub db_name: Option<String>,
    pub db_user: Option<String>,
    #[serde(skip)]
    pub db_password_encrypted: Option<Encrypted<String>>,
    pub git_provider_id: Option<u64>,
    pub ssh_key_id: Option<u64>,
    #[default]
    pub deploy_mode: DeployMode,
    /// `SwarmSettings` as JSON; only read when `deploy_mode` is `swarm`.
    pub swarm_settings: Option<String>,
    /// The user's explicit choice; read it through `swarm_target_on`.
    pub swarm_target: Option<SwarmTarget>,
    /// Retired: deploys push to `registry_id`. Kept because the column exists.
    pub swarm_registry_id: Option<u64>,
    pub swarm_last_update_state: Option<String>,
    pub swarm_image_digest: Option<String>,
    pub registry_id: Option<u64>,
    pub install_command: Option<String>,
    pub build_command: Option<String>,
    pub start_command: Option<String>,
    #[default]
    pub auto_deploy: bool,
    #[default]
    pub port: i32,
    pub domain: Option<String>,
    #[serde(skip)]
    pub env_vars_encrypted: Option<Encrypted<String>>,
    #[default]
    pub status: ServiceStatus,
    pub container_id: Option<String>,
    pub last_deployed_at: Option<Timestamp>,
    /// Set while a push waits for the running deployment to finish.
    #[serde(skip)]
    pub pending_deploy_at: Option<Timestamp>,
    #[serde(skip)]
    pub pending_deploy_commit: Option<String>,
    #[serde(skip)]
    pub pending_deploy_request_id: Option<String>,
    pub source_type: Option<String>,
    pub build_type: Option<String>,
    pub runtime: Option<String>,
    pub build_path: Option<String>,
    /// Where the uploaded archive is kept on the application's storage disk.
    pub drop_archive_path: Option<String>,
    pub drop_archive_name: Option<String>,
    pub drop_archive_size: Option<i64>,
    /// The one directory the archive unpacks into, which the build starts from.
    pub drop_archive_root: Option<String>,
    pub drop_build_path: Option<String>,
    /// The framework preset id the uploaded archive's manifest files pointed to.
    pub detected_framework: Option<String>,
    pub docker_context_path: Option<String>,
    pub docker_build_stage: Option<String>,
    pub railpack_version: Option<String>,
    pub heroku_version: Option<String>,
    pub publish_directory: Option<String>,
    #[default]
    pub is_static_spa: bool,
    pub command_args: Option<String>,
    pub watch_paths: Option<String>,
    #[default]
    pub enable_submodules: bool,
    pub cpu_reservation: Option<String>,
    pub memory_reservation: Option<String>,
    #[default]
    pub replicas: i32,
    pub external_port: Option<i32>,
    pub external_grpc_port: Option<i32>,
    pub external_admin_port: Option<i32>,
    /// libSQL: `primary`, `replica` or `standalone`.
    #[default]
    pub sqld_node: String,
    pub sqld_primary_url: Option<String>,
    #[default]
    pub enable_namespaces: bool,
    #[default]
    pub randomize_names: bool,
    pub randomize_suffix: Option<String>,
    pub custom_networks: Option<String>,
    #[default]
    pub detach_default_network: bool,
    pub healthcheck_path: Option<String>,
    #[default]
    pub healthcheck_interval: i32,
    #[default]
    pub healthcheck_timeout: i32,
    #[default]
    pub healthcheck_retries: i32,
    pub postgres_config: Option<String>,
    pub restart_policy: Option<String>,
    pub stop_grace_period: Option<i32>,
    pub log_driver: Option<String>,
    pub container_labels: Option<String>,
    pub healthcheck_command: Option<String>,
    #[default]
    pub pull_images: bool,
    #[serde(skip)]
    pub webhook_token_encrypted: Option<Encrypted<String>>,
    pub stats_cpu_percent: Option<f64>,
    pub stats_mem_used: Option<i64>,
    pub stats_mem_limit: Option<i64>,
    pub stats_at: Option<Timestamp>,
    #[default]
    pub analytics_enabled: bool,
    /// Requests logged before this are never counted, however far behind the log reader is.
    pub analytics_enabled_at: Option<Timestamp>,
    /// Files patches wrote in the checkout, removed before the next checkout.
    #[serde(skip)]
    pub patched_paths: Option<Json<Vec<String>>>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub project: BelongsTo<Project>,
    #[belongs_to]
    pub server: BelongsTo<Option<Server>>,
    #[has_many]
    pub deployments: HasMany<Deployment>,
    #[has_many]
    pub domains: HasMany<ServiceDomain>,
    #[has_many]
    pub ports: HasMany<ServicePort>,
    #[has_many]
    pub mounts: HasMany<ServiceMount>,
    #[has_many]
    pub patches: HasMany<ServicePatch>,
    #[has_many]
    pub redirects: HasMany<ServiceRedirect>,
    #[has_many]
    pub backups: HasMany<ServiceBackup>,
    #[has_many]
    pub schedules: HasMany<Schedule>,
    /// Set by a client that wants a retried create to find this service again.
    #[serde(skip_serializing)]
    pub request_id: Option<String>,
}

impl Service {
    /// Runs on the host's Swarm rather than as a container of its own.
    pub fn on_swarm(&self) -> bool {
        self.deploy_mode == DeployMode::Swarm
    }

    /// Builds from a Git checkout, which patchfiles can change.
    pub fn takes_patches(&self) -> bool {
        takes_patches(self)
    }

    /// A compose service deployed with `docker stack deploy`, so its services run as Swarm tasks.
    pub fn is_stack(&self) -> bool {
        self.kind == ServiceKind::Compose
            && self
                .compose_type
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("stack"))
    }

    /// Its workload is Swarm tasks, so cluster commands go to a manager.
    pub fn runs_on_cluster(&self) -> bool {
        self.on_swarm() || self.is_stack()
    }

    /// The target that applies when the service sits on `server`.
    pub fn swarm_target_on(&self, server: &Server) -> SwarmTarget {
        self.swarm_target.unwrap_or_else(|| SwarmTarget::default_for(server))
    }

    /// Why deploying as `mode`/`target` on `to` would start the service away from the data it
    /// already has, which it would see as an empty disk. `None` when the data stays reachable.
    pub async fn stranded_data(
        &self,
        mode: DeployMode,
        target: Option<SwarmTarget>,
        to: &Server,
    ) -> laravel::Result<Option<String>> {
        let stays_standalone = !self.on_swarm() && mode == DeployMode::Standalone;
        if self.kind == ServiceKind::Compose || stays_standalone {
            return Ok(None);
        }
        let Some(from) = self.server_id else {
            return Ok(None);
        };
        let pin = self
            .swarm()
            .ok()
            .and_then(|settings| settings.pinned_node)
            .filter(|_| self.on_swarm());
        if (pin.is_none() && self.last_deployed_at.is_none()) || !self.keeps_data().await? {
            return Ok(None);
        }
        let Some(from) = Server::find(from).await? else {
            return Ok(None);
        };

        let anywhere = mode == DeployMode::Swarm
            && target.unwrap_or_else(|| SwarmTarget::default_for(to)) == SwarmTarget::Anywhere;
        let same_cluster = from.swarm_cluster_id.is_some() && from.swarm_cluster_id == to.swarm_cluster_id;
        let same_node = from.id == to.id
            || (same_cluster && from.swarm_node_id.is_some() && from.swarm_node_id == to.swarm_node_id);
        let reachable = match &pin {
            // The saved pin keeps an unpinned service next to its data, inside one cluster.
            Some(_) if anywhere => from.id == to.id || same_cluster,
            Some(node) => {
                (from.id == to.id || same_cluster)
                    && hostname_of(to)
                        .await?
                        .is_some_and(|name| name.eq_ignore_ascii_case(node))
            }
            // A first Swarm deploy pins the data to the manager that runs it.
            None if anywhere => from.id == to.id && (self.on_swarm() || from.swarm_manager()),
            None => same_node,
        };

        Ok((!reachable).then(|| {
            let holder = pin.unwrap_or(from.name);
            format!("Data is on {holder}. Move it first, or set the target back.")
        }))
    }

    /// Databases, and anything with a volume or bind mount, leave data on the node they ran on.
    async fn keeps_data(&self) -> laravel::Result<bool> {
        if self.kind == ServiceKind::Database {
            return Ok(true);
        }
        ServiceMount::query()
            .filter(ServiceMount::service_id.eq(self.id) & ServiceMount::mount_type.ne("file"))
            .exists()
            .await
    }

    /// The replica count to deploy and show, wherever it was set from.
    pub fn desired_replicas(&self) -> u64 {
        let replicas = u64::try_from(self.replicas).unwrap_or(1);
        match self.kind {
            ServiceKind::Database => replicas.min(MAX_DATABASE_REPLICAS),
            _ => replicas,
        }
    }

    /// The stored Swarm settings; empty when none were saved.
    pub fn swarm(&self) -> Result<SwarmSettings, String> {
        match self
            .swarm_settings
            .as_deref()
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
        {
            Some(raw) => SwarmSettings::from_json(raw),
            None => Ok(SwarmSettings::default()),
        }
    }
}

/// The node's hostname as the last stored read of a cluster reported it.
async fn hostname_of(server: &Server) -> laravel::Result<Option<String>> {
    let Some(node_id) = server.swarm_node_id.as_deref() else {
        return Ok(None);
    };
    let peers = server.accessible_peers().await?;
    let mut snapshots = SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.is_in(peers.iter().map(|peer| peer.id).collect::<Vec<_>>()))
        .get()
        .await?;
    snapshots.sort_by_key(|snapshot| std::cmp::Reverse(snapshot.synced_at));
    Ok(snapshots
        .iter()
        .filter_map(SwarmSnapshot::overview)
        .flat_map(|overview| overview.nodes)
        .find(|node| node.id == node_id)
        .map(|node| node.hostname))
}

pub struct ServicePolicy;

#[policy]
impl ServicePolicy {
    pub fn view(user: &User, service: &Service) -> bool {
        service
            .project
            .try_loaded()
            .is_some_and(|project| can_use(user, project.user_id, project.workspace_id))
    }

    pub fn update(user: &User, service: &Service) -> bool {
        service
            .project
            .try_loaded()
            .is_some_and(|project| can_use(user, project.user_id, project.workspace_id))
    }

    pub fn delete(user: &User, service: &Service) -> bool {
        service
            .project
            .try_loaded()
            .is_some_and(|project| can_use(user, project.user_id, project.workspace_id))
    }
}
