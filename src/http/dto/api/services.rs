use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::{DeployMode, ServerStatus, Service, ServiceKind, ServiceStatus, SwarmTarget};

#[laravel::input]
pub struct CreateServiceOptions {
    /// Repeating it in the same project returns the service it first created.
    pub request_id: Option<String>,
}

#[laravel::query]
pub struct ListServicesQuery {
    pub project_id: Option<u64>,
    pub environment_id: Option<u64>,
    pub server_id: Option<u64>,
    pub name: Option<String>,
    pub max_page_size: Option<u64>,
    pub page_token: Option<String>,
}

/// `config` is what was asked for and only changes when someone edits it; `runtime` is what the
/// panel last saw happen.
#[derive(Serialize)]
pub struct ServiceResource {
    pub id: u64,
    pub project_id: u64,
    pub config: ServiceConfig,
    pub runtime: ServiceRuntime,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// What became of the workload a change of server or deploy mode left behind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Serialize)]
pub struct ServiceRuntime {
    pub status: ServiceStatus,
    pub server_status: Option<ServerStatus>,
    pub active_deployment_id: Option<u64>,
    pub container_id: Option<String>,
    pub image_digest: Option<String>,
    pub swarm_update_state: Option<String>,
    pub last_deployed_at: Option<Timestamp>,
}

/// Writable fields, under the names `POST` and `PATCH` take them. Variables have their own
/// endpoint, and the database password is write-only.
#[derive(Serialize)]
pub struct ServiceConfig {
    pub environment_id: Option<u64>,
    pub server_id: Option<u64>,
    pub name: String,
    pub description: Option<String>,
    pub kind: ServiceKind,
    pub image: Option<String>,
    pub repo_url: Option<String>,
    pub branch: String,
    pub dockerfile_path: Option<String>,
    pub compose_type: Option<String>,
    /// This and the other optional fields below can embed credentials, so they are only present
    /// for a token with the `secrets` scope.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compose_yaml: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_args: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_labels: Option<String>,
    pub has_compose_yaml: bool,
    pub has_env_vars: bool,
    pub has_db_password: bool,
    pub cpu_limit: Option<String>,
    pub memory_limit: Option<String>,
    pub cpu_reservation: Option<String>,
    pub memory_reservation: Option<String>,
    pub db_kind: Option<String>,
    pub db_name: Option<String>,
    pub db_user: Option<String>,
    pub git_provider_id: Option<u64>,
    pub ssh_key_id: Option<u64>,
    pub registry_id: Option<u64>,
    pub install_command: Option<String>,
    pub build_command: Option<String>,
    pub start_command: Option<String>,
    pub auto_deploy: bool,
    pub port: i32,
    pub domain: Option<String>,
    pub source_type: Option<String>,
    pub build_type: Option<String>,
    pub runtime: Option<String>,
    pub build_path: Option<String>,
    pub docker_context_path: Option<String>,
    pub docker_build_stage: Option<String>,
    pub railpack_version: Option<String>,
    pub heroku_version: Option<String>,
    pub publish_directory: Option<String>,
    pub is_static_spa: bool,
    pub watch_paths: Option<String>,
    pub enable_submodules: bool,
    pub replicas: i32,
    pub deploy_mode: DeployMode,
    pub swarm_target: Option<SwarmTarget>,
    pub external_port: Option<i32>,
    pub external_grpc_port: Option<i32>,
    pub external_admin_port: Option<i32>,
    pub sqld_node: String,
    pub sqld_primary_url: Option<String>,
    pub enable_namespaces: bool,
    pub randomize_names: bool,
    pub randomize_suffix: Option<String>,
    pub custom_networks: Option<String>,
    pub detach_default_network: bool,
    pub healthcheck_path: Option<String>,
    pub healthcheck_command: Option<String>,
    pub healthcheck_interval: i32,
    pub healthcheck_timeout: i32,
    pub healthcheck_retries: i32,
    pub postgres_config: Option<String>,
    pub restart_policy: Option<String>,
    pub stop_grace_period: Option<i32>,
    pub log_driver: Option<String>,
    pub pull_images: bool,
}

impl ServiceResource {
    pub fn new(
        service: Service,
        secrets: bool,
        server_status: Option<ServerStatus>,
        active_deployment_id: Option<u64>,
    ) -> Self {
        let filled = |value: &Option<laravel::crypt::Encrypted<String>>| {
            value.as_ref().is_some_and(|v| !v.to_string().is_empty())
        };
        let has_env_vars = filled(&service.env_vars_encrypted);
        let has_db_password = filled(&service.db_password_encrypted);
        let has_compose_yaml = service.compose_yaml.as_deref().is_some_and(|yaml| !yaml.is_empty());
        let url = |value: Option<String>| match secrets {
            true => value,
            false => value.map(|value| without_credentials(&value)),
        };
        let secret = |value: Option<String>| value.filter(|_| secrets);

        Self {
            id: service.id,
            project_id: service.project_id,
            runtime: ServiceRuntime {
                status: service.status,
                server_status,
                active_deployment_id,
                container_id: service.container_id,
                image_digest: service.swarm_image_digest,
                swarm_update_state: service.swarm_last_update_state,
                last_deployed_at: service.last_deployed_at,
            },
            config: ServiceConfig {
                environment_id: service.environment_id,
                server_id: service.server_id,
                name: service.name,
                description: service.description,
                kind: service.kind,
                image: url(service.image),
                repo_url: url(service.repo_url),
                branch: service.branch,
                dockerfile_path: service.dockerfile_path,
                compose_type: service.compose_type,
                compose_yaml: secret(service.compose_yaml),
                command_args: secret(service.command_args),
                container_labels: secret(service.container_labels),
                has_compose_yaml,
                has_env_vars,
                has_db_password,
                cpu_limit: service.cpu_limit,
                memory_limit: service.memory_limit,
                cpu_reservation: service.cpu_reservation,
                memory_reservation: service.memory_reservation,
                db_kind: service.db_kind,
                db_name: service.db_name,
                db_user: service.db_user,
                git_provider_id: service.git_provider_id,
                ssh_key_id: service.ssh_key_id,
                registry_id: service.registry_id,
                install_command: service.install_command,
                build_command: service.build_command,
                start_command: service.start_command,
                auto_deploy: service.auto_deploy,
                port: service.port,
                domain: service.domain,
                source_type: service.source_type,
                build_type: service.build_type,
                runtime: service.runtime,
                build_path: service.build_path,
                docker_context_path: service.docker_context_path,
                docker_build_stage: service.docker_build_stage,
                railpack_version: service.railpack_version,
                heroku_version: service.heroku_version,
                publish_directory: service.publish_directory,
                is_static_spa: service.is_static_spa,
                watch_paths: service.watch_paths,
                enable_submodules: service.enable_submodules,
                replicas: service.replicas,
                deploy_mode: service.deploy_mode,
                swarm_target: service.swarm_target,
                external_port: service.external_port,
                external_grpc_port: service.external_grpc_port,
                external_admin_port: service.external_admin_port,
                sqld_node: service.sqld_node,
                sqld_primary_url: url(service.sqld_primary_url),
                enable_namespaces: service.enable_namespaces,
                randomize_names: service.randomize_names,
                randomize_suffix: service.randomize_suffix,
                custom_networks: service.custom_networks,
                detach_default_network: service.detach_default_network,
                healthcheck_path: service.healthcheck_path,
                healthcheck_command: service.healthcheck_command,
                healthcheck_interval: service.healthcheck_interval,
                healthcheck_timeout: service.healthcheck_timeout,
                healthcheck_retries: service.healthcheck_retries,
                postgres_config: service.postgres_config,
                restart_policy: service.restart_policy,
                stop_grace_period: service.stop_grace_period,
                log_driver: service.log_driver,
                pull_images: service.pull_images,
            },
            created_at: service.created_at,
            updated_at: service.updated_at,
            note: None,
        }
    }
}

/// Drops the `user:password@` of a URL or image reference. A digest and an scp-style `git@host:`
/// stay.
fn without_credentials(value: &str) -> String {
    let (scheme, rest) = match value.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, value),
    };
    let end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = match authority.rsplit_once('@') {
        Some((user, host)) if scheme.is_some() || (user.contains(':') && !host.starts_with("sha")) => host,
        _ => authority,
    };
    match scheme {
        Some(scheme) => format!("{scheme}://{host}{path}"),
        None => format!("{host}{path}"),
    }
}
