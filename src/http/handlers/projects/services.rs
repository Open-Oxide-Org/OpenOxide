use std::collections::HashSet;
use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::cache;
use laravel::db;
use laravel::http::StatusCode;
use laravel::http::{Json, Query};
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::{Sometimes, invalid};
use os::exec::ExecError;

use crate::actions;
use crate::actions::deployments::operation_lock;
use crate::events::{AuditRecorded, DashboardInvalidated, DashboardScope};
use crate::http::dto::deployments::ClearDeploymentsQuery;
use crate::http::dto::errors::ApiError;
use crate::http::dto::git_providers::SshKeyOption;
use crate::http::dto::servers::OpenTerminalInput;
use crate::http::dto::services::{
    ContainerLogsQuery, ContainerLogsResponse, DeleteServiceQuery, DependencyDirection, InstallTemplate,
    RotateWebhookResponse, ServiceDependency, ServiceSecrets, ServiceView, StoreService, UpdateService,
};
use crate::http::handlers::{projects, servers};
use crate::jobs::deploy_service::{ComposePlan, compose_plan, compose_service_names, container_name};
use crate::models::{
    AuditChange, DeployMode, Deployment, DeploymentStatus, Destination, Environment, GitProvider, Project,
    ProjectPolicy, Registry, Schedule, Server, ServerPolicy, Service, ServiceBackup, ServiceBackupRun, ServiceDomain,
    ServiceKind, ServiceMount, ServicePolicy, ServicePort, ServiceRedirect, ServiceSecurity, ServiceStatus, SshKey,
    SwarmTarget, User, Workspace,
};
use crate::services::deploy::swarm::settings::{DATABASE_REPLICAS, MAX_DATABASE_REPLICAS, ModeKind};
use crate::services::deploy::swarm::task_location::{LocationError, runs_tasks, task_location};
use crate::services::deploy::{
    LOG_DRIVERS, RESTART_POLICIES, compose_error, compose_includes, memory_limit, parse_labels, parse_networks,
    replica_lines, restart_stack, retire_from_host, service_logs, sqld_error, stack_logs, stack_services,
};
use crate::services::git;
use crate::services::log_files;
use crate::services::public_ip;
use crate::services::server_executor::ServerExecutor;
use crate::services::studio_targets;
use crate::services::swarm;
use crate::services::templates::{self, ResolveOptions, TemplateDefaults};
use crate::services::terminal;
use crate::services::topology;
use crate::services::vault;
use os::docker::DockerCli;
use os::docker::query::filter::ContainerFilter;

const CONTAINER_TIMEOUT: Duration = Duration::from_secs(60);

/// Authorizes, then resolves the executor for the service's server. Never the panel host itself.
pub(crate) async fn load_authorized_service(
    user: &User,
    service_id: u64,
    ability: fn(&User, &Service) -> bool,
) -> laravel::Result<(Service, ServerExecutor)> {
    let service = Service::query()
        .with((Service::project, Service::server))
        .find_or_fail(service_id)
        .await?;
    user.authorize(ability, &service).await?;

    let server = service
        .server
        .try_loaded()
        .and_then(|server| server.as_ref())
        .ok_or_else(|| host_unavailable("Service has no server assigned."))?;
    // Cluster workloads are operated from a manager, which may not be the server the service names.
    let control;
    let server = if service.runs_on_cluster() {
        control = swarm::resolve(server)
            .await
            .map_err(|error| host_unavailable(&error))?
            .control;
        &control
    } else {
        server
    };
    let executor = ServerExecutor::new(server).map_err(|error| host_unavailable(&error))?;

    Ok((service, executor))
}

fn host_unavailable(message: &str) -> laravel::Error {
    ApiError::response(StatusCode::CONFLICT, "host_unavailable", message)
}

fn remote_failed(action: &str, error: ExecError) -> laravel::Error {
    ApiError::response(
        StatusCode::BAD_GATEWAY,
        "remote_failed",
        format!("docker {action} failed: {error}"),
    )
}

#[derive(Clone, Copy)]
pub(crate) enum ContainerOperation {
    Start,
    Stop,
    Restart,
}

impl ContainerOperation {
    /// A compose stack is addressed as its project; everything else is one named container.
    async fn run(self, executor: &ServerExecutor, service: &Service) -> laravel::Result<()> {
        let docker = executor.docker(CONTAINER_TIMEOUT);
        let action = match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        };
        if service.on_swarm() && service.kind != ServiceKind::Compose {
            let stack = crate::services::deploy::swarm::stack_name(service.id as i64);
            return match self {
                Self::Start => {
                    let replicas = u32::try_from(service.desired_replicas().max(1)).unwrap_or(u32::MAX);
                    scale_swarm(&docker, service, &stack, replicas, action).await
                }
                // Scaling to none keeps the spec, networks and volumes, and `services.replicas` keeps the count.
                Self::Stop => scale_swarm(&docker, service, &stack, 0, action).await,
                Self::Restart => restart_stack(&docker, &stack)
                    .await
                    .map_err(|error| remote_failed(action, error)),
            };
        }
        let result = if service.kind == ServiceKind::Compose {
            let stack = stack(service)?;
            // Swarm has no stop: removing the stack is how it stops, and a deploy brings it back.
            if stack.stack {
                return match self {
                    Self::Start => Err(deploy_to_start()),
                    Self::Stop => docker
                        .stacks()
                        .remove(&stack.project)
                        .run()
                        .await
                        .map(drop)
                        .map_err(|error| remote_failed(action, error)),
                    Self::Restart => restart_stack(&docker, &stack.project)
                        .await
                        .map_err(|error| remote_failed(action, error)),
                };
            }
            let compose = docker.compose();
            match self {
                Self::Start => {
                    let start = compose.start().project(stack.project);
                    start.file(stack.file).env_file(stack.env_path).run().await
                }
                Self::Stop => {
                    let stop = compose.stop().project(stack.project);
                    stop.file(stack.file).env_file(stack.env_path).run().await
                }
                Self::Restart => {
                    let restart = compose.restart(Vec::<String>::new()).project(stack.project);
                    restart.file(stack.file).env_file(stack.env_path).run().await
                }
            }
        } else {
            let container = docker.container(container_name(service.id));
            match self {
                Self::Start => container.start().run().await,
                Self::Stop => container.stop().run().await,
                Self::Restart => container.restart().run().await,
            }
        };
        result.map(drop).map_err(|error| remote_failed(action, error))
    }
}

/// Changes a deployed Swarm service's task count without touching the replica count it has saved.
async fn scale_swarm(
    docker: &DockerCli,
    service: &Service,
    stack: &str,
    replicas: u32,
    action: &str,
) -> laravel::Result<()> {
    let settings = service
        .swarm()
        .map_err(|error| ApiError::response(StatusCode::CONFLICT, "invalid_swarm_settings", error))?;
    if settings.mode_kind() != ModeKind::Replicated {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "not_replicated",
            "Global and job services cannot be stopped or started; they run one task per node or per completion.",
        ));
    }

    let name = format!("{stack}_app");
    let deployed = stack_services(docker, stack)
        .await
        .map_err(|error| remote_failed(action, error))?;
    if !deployed.contains(&name) {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "deploy_to_start",
            "This service is not deployed on Swarm yet. Deploy it first.",
        ));
    }

    docker
        .services()
        .scale()
        .service(&name, replicas)
        .detach()
        .run()
        .await
        .map(drop)
        .map_err(|error| remote_failed(action, error))
}

/// A Swarm stack stops by being removed, so only a deployment brings it back.
fn deploy_to_start() -> laravel::Error {
    ApiError::response(
        StatusCode::CONFLICT,
        "deploy_to_start",
        "A Swarm stack is started by deploying it.",
    )
}

fn stack(service: &Service) -> laravel::Result<ComposePlan> {
    compose_plan(service, "").map_err(|error| ApiError::response(StatusCode::CONFLICT, "invalid_compose_source", error))
}

/// Stops or restarts the container while holding the service's operation lock, so a deployment
/// cannot start underneath it.
pub(crate) async fn operate_container(
    service: &mut Service,
    executor: &ServerExecutor,
    operation: ContainerOperation,
    status: ServiceStatus,
) -> laravel::Result<()> {
    let busy = || {
        ApiError::response(
            StatusCode::CONFLICT,
            "deployment_in_progress",
            "Another operation on this service is in progress.",
        )
    };

    cache::lock(&actions::deployments::operation_lock(service.id), 2.minutes())?
        .get(async || {
            let deploying = Deployment::query()
                .filter(Deployment::service_id.eq(service.id) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
                .exists()
                .await?;
            if deploying {
                return Err(busy());
            }
            operation.run(executor, service).await?;
            update!(service { status: status }).await?;
            Ok(())
        })
        .await?
        .ok_or_else(busy)
}

async fn authorized_server(user: &User, server_id: Option<u64>) -> laravel::Result<Option<Server>> {
    let Some(id) = server_id else {
        return Ok(None);
    };
    let server = Server::query().find_or_fail(id).await?;
    user.authorize(ServerPolicy::view, &server).await?;

    Ok(Some(server))
}

/// New services land on Swarm when their server is in one: managers, and workers with a manager the
/// panel knows. The cached state is refreshed first because the periodic sync skips servers that
/// never opted in. Compose keeps its own stack flow, and libSQL stays standalone as in Dokploy.
async fn default_deploy_mode(server: Option<&mut Server>, kind: ServiceKind, libsql: bool) -> DeployMode {
    let Some(server) = server.filter(|_| kind != ServiceKind::Compose && !libsql) else {
        return DeployMode::Standalone;
    };
    let fresh = server
        .swarm_checked_at
        .is_some_and(|at| laravel::now().timestamp().as_second() - at.as_second() < 60);
    if !server.swarm_manager() && !fresh {
        let refresh = swarm::sync(server);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), refresh).await;
    }

    if server.swarm_manager() || (server.swarm_worker() && server.control_server().await.is_ok()) {
        DeployMode::Swarm
    } else {
        DeployMode::Standalone
    }
}

/// The mode a new service gets, refusing a requested mode or target that could never deploy.
async fn new_deploy_mode(form: &StoreService, mut server: Option<Server>) -> laravel::Result<DeployMode> {
    let libsql = is_libsql(form.db_kind.as_deref(), form.image.as_deref());
    check_swarm_choice(form.kind, libsql, form.deploy_mode, form.swarm_target)?;
    let mode = match form.deploy_mode {
        Some(mode) => mode,
        None => default_deploy_mode(server.as_mut(), form.kind, libsql).await,
    };
    if form.deploy_mode == Some(DeployMode::Swarm) || form.swarm_target.is_some() {
        let Some(server) = &server else {
            invalid!(deploy_mode => "Pick a server before choosing Swarm.");
        };
        if mode != DeployMode::Swarm && form.deploy_mode.is_some() {
            invalid!(swarm_target => "A target only applies to Swarm services.");
        }
        ensure_swarm(server).await?;
        if let Some(target) = form.swarm_target {
            check_target(target, server)?;
        }
        return Ok(DeployMode::Swarm);
    }
    Ok(mode)
}

/// Compose and libSQL have no Swarm mode of their own. A libSQL replica follows its primary's
/// address, which only holds while both stay standalone.
fn check_swarm_choice(
    kind: ServiceKind,
    libsql: bool,
    mode: Option<DeployMode>,
    target: Option<SwarmTarget>,
) -> laravel::Result<()> {
    let wanted = mode == Some(DeployMode::Swarm);
    if kind == ServiceKind::Compose {
        if wanted {
            invalid!(deploy_mode => "Compose services reach Swarm through the STACK type.");
        }
        if target.is_some() {
            invalid!(swarm_target => "A compose stack is placed by its own compose file.");
        }
    }
    if kind == ServiceKind::Database && libsql {
        if wanted {
            invalid!(deploy_mode => "libSQL runs standalone only.");
        }
        if target.is_some() {
            invalid!(swarm_target => "libSQL runs standalone only, so it has no Swarm target.");
        }
    }
    Ok(())
}

fn swarm_unavailable(message: String) -> laravel::Error {
    ApiError::response(StatusCode::CONFLICT, "swarm_unavailable", message)
}

/// Swarm needs a server in a Swarm whose manager the panel can reach.
async fn ensure_swarm(server: &Server) -> laravel::Result<()> {
    if server.swarm_role.is_none() {
        return Err(swarm_unavailable(format!(
            "{} is not in a Swarm. Initialise or join one from Infrastructure first.",
            server.name
        )));
    }
    swarm::resolve(server).await.map(drop).map_err(swarm_unavailable)
}

fn check_target(target: SwarmTarget, server: &Server) -> laravel::Result<()> {
    target.placement(server).map(drop).map_err(swarm_unavailable)
}

/// The environment must be in the service's project; the integrations must be the user's own.
async fn ensure_references_owned(
    user: &User,
    project_id: u64,
    environment_id: Option<u64>,
    git_provider_id: Option<u64>,
    ssh_key_id: Option<u64>,
    registry_id: Option<u64>,
) -> laravel::Result<()> {
    let scope = Workspace::active(user).await?.scope();
    if let Some(id) = environment_id
        && !Environment::query()
            .filter(Environment::id.eq(id) & Environment::project_id.eq(project_id))
            .exists()
            .await?
    {
        invalid!(environment_id => "Selected environment was not found.");
    }
    if let Some(id) = git_provider_id
        && !GitProvider::query()
            .filter(GitProvider::id.eq(id) & crate::in_workspace!(GitProvider, scope))
            .exists()
            .await?
    {
        invalid!(git_provider_id => "Selected Git provider was not found.");
    }
    if let Some(id) = ssh_key_id
        && !SshKey::query()
            .filter(SshKey::id.eq(id) & crate::in_workspace!(SshKey, scope) & SshKey::is_local.is_null())
            .exists()
            .await?
    {
        invalid!(ssh_key_id => "Selected SSH key was not found.");
    }
    if let Some(id) = registry_id
        && !Registry::query()
            .filter(Registry::id.eq(id) & crate::in_workspace!(Registry, scope))
            .exists()
            .await?
    {
        invalid!(registry_id => "Selected registry was not found.");
    }

    Ok(())
}

/// Applies to a newly chosen source only, so a service saved earlier can still be edited.
async fn ensure_source_enabled(git_provider_id: Option<u64>, source_type: Option<&str>) -> laravel::Result<()> {
    if source_type.is_some_and(git::is_disabled) {
        invalid!(source_type => git::BITBUCKET_DISABLED);
    }
    if let Some(id) = git_provider_id
        && let Some(provider) = GitProvider::find(id).await?
        && git::is_disabled(&provider.provider_type)
    {
        invalid!(git_provider_id => git::BITBUCKET_DISABLED);
    }
    Ok(())
}

pub async fn show(Authenticated(user): Authenticated<User>, service: Service) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    let service = Service::query()
        .with((Service::project, Service::server))
        .find_or_fail(service.id)
        .await?;
    user.authorize(ServicePolicy::view, &service).await?;

    let project = service
        .project
        .try_loaded()
        .cloned()
        .ok_or_else(|| laravel::Error::msg("Service project not found"))?;

    let (
        environments,
        servers,
        git_providers,
        ssh_keys,
        registries,
        destinations,
        domains,
        ports,
        mounts,
        redirects,
        securities,
        backups,
        deployments,
        schedules,
    ) = tokio::try_join!(
        project.environments().order_by(Environment::id.asc()).get(),
        Server::query()
            .filter(crate::workspace_servers!(scope))
            .order_by(Server::id.desc())
            .get(),
        GitProvider::query()
            .filter(crate::in_workspace!(GitProvider, scope))
            .order_by(GitProvider::name.asc())
            .get(),
        SshKey::query()
            .filter(crate::in_workspace!(SshKey, scope) & SshKey::is_local.is_null())
            .order_by(SshKey::name.asc())
            .get(),
        Registry::query()
            .filter(crate::in_workspace!(Registry, scope))
            .order_by(Registry::name.asc())
            .get(),
        Destination::query()
            .filter(crate::in_workspace!(Destination, scope))
            .order_by(Destination::name.asc())
            .get(),
        ServiceDomain::query()
            .filter(ServiceDomain::service_id.eq(service.id))
            .order_by(ServiceDomain::id.desc())
            .get(),
        ServicePort::query()
            .filter(ServicePort::service_id.eq(service.id))
            .order_by(ServicePort::id.desc())
            .get(),
        ServiceMount::query()
            .filter(ServiceMount::service_id.eq(service.id))
            .order_by(ServiceMount::id.desc())
            .get(),
        ServiceRedirect::query()
            .filter(ServiceRedirect::service_id.eq(service.id))
            .order_by(ServiceRedirect::id.desc())
            .get(),
        ServiceSecurity::query()
            .filter(ServiceSecurity::service_id.eq(service.id))
            .order_by(ServiceSecurity::id.desc())
            .get(),
        ServiceBackup::query()
            .filter(ServiceBackup::service_id.eq(service.id))
            .order_by(ServiceBackup::id.desc())
            .get(),
        Deployment::query()
            .filter(Deployment::service_id.eq(service.id))
            .order_by(Deployment::id.desc())
            .limit(30)
            .get(),
        Schedule::query()
            .filter(Schedule::service_id.eq(service.id))
            .order_by(Schedule::id.desc())
            .get(),
    )?;

    let backup_runs = ServiceBackupRun::query()
        .filter(ServiceBackupRun::service_backup_id.is_in(backups.iter().map(|backup| backup.id).collect::<Vec<_>>()))
        .order_by(ServiceBackupRun::id.desc())
        .limit(100)
        .get()
        .await?;

    let dependencies = service_dependencies(&service, &project, &environments, &servers).await?;
    // `None` asks the page to discover them from the running containers.
    let studio_targets = match service.kind {
        ServiceKind::Compose => studio_targets::pasted_compose(&service).map(|yaml| {
            let env = service.env_vars_encrypted.as_ref().map(|vars| vars.as_str());
            studio_targets::compose_targets(yaml, env.unwrap_or_default())
        }),
        _ => Some(
            studio_targets::linked_databases(&service, &project, &environments, &servers)
                .await?
                .into_iter()
                .map(|link| link.target)
                .collect(),
        ),
    };
    // Their containers may be on any node, so the page reads their state from the tasks.
    let cluster_services: Vec<u64> = project
        .services()
        .get()
        .await?
        .iter()
        .filter(|sibling| runs_tasks(sibling))
        .map(|sibling| sibling.id)
        .collect();
    let service_view = ServiceView::new(service, &servers);
    let servers = servers
        .into_iter()
        .map(|server| {
            let mut value = serde_json::to_value(&server).unwrap_or_default();
            value["public_ip"] = serde_json::json!(public_ip::server_public_ip(&server));
            value
        })
        .collect::<Vec<_>>();

    Ok(inertia::render(
        "ServiceShow",
        props! {
            project => project,
            service => service_view,
            environments => environments,
            servers => servers,
            gitProviders => crate::http::handlers::git_providers::to_views(git_providers),
            sshKeys => ssh_keys.into_iter().map(|key| SshKeyOption {
                key_type: key.public_key.split_whitespace().next().map(str::to_string),
                id: key.id,
                name: key.name,
                fingerprint: key.fingerprint,
            }).collect::<Vec<_>>(),
            registries => registries,
            destinations => destinations,
            domains => domains,
            ports => ports,
            mounts => mounts,
            redirects => redirects,
            securities => securities,
            backups => backups,
            backupRuns => backup_runs_with_output(backup_runs).await,
            deployments => crate::http::handlers::deployments::with_logs(deployments).await,
            schedules => schedules,
            dependencies => dependencies,
            clusterServices => cluster_services,
            studioTargets => studio_targets,
        },
    ))
}

/// What this service calls and what calls it, from the project's environment variables.
async fn service_dependencies(
    service: &Service,
    project: &Project,
    environments: &[Environment],
    servers: &[Server],
) -> laravel::Result<Vec<ServiceDependency>> {
    let siblings = project.services().get().await?;
    let edges = topology::project_edges(&siblings, servers, environments).await?;
    let server_name = |id: Option<u64>| {
        id.and_then(|id| servers.iter().find(|server| server.id == id))
            .map(|server| server.name.clone())
    };
    Ok(edges
        .into_iter()
        .filter_map(|edge| {
            let (direction, other_id, server_id) = if edge.source_service_id == service.id {
                (
                    DependencyDirection::Outgoing,
                    edge.target_service_id,
                    edge.target_server_id,
                )
            } else if edge.target_service_id == service.id {
                (
                    DependencyDirection::Incoming,
                    edge.source_service_id,
                    edge.source_server_id,
                )
            } else {
                return None;
            };
            let other = siblings.iter().find(|candidate| candidate.id == other_id)?;
            Some(ServiceDependency {
                direction,
                kind: edge.kind,
                env_key: edge.env_key,
                protocol: edge.protocol,
                port: edge.port,
                service_id: other.id,
                name: other.name.clone(),
                status: other.status,
                service_kind: other.kind,
                db_kind: other.db_kind.clone(),
                image: other.image.clone(),
                repo_url: other.repo_url.clone(),
                template_id: other.template_id.clone(),
                template_logo: other.template_logo.clone(),
                runtime: other.runtime.clone(),
                compose_yaml: other.compose_yaml.clone(),
                compose_type: other.compose_type.clone(),
                source_type: other.source_type.clone(),
                container_id: other.container_id.clone(),
                server_id,
                server_status: servers
                    .iter()
                    .find(|server| Some(server.id) == server_id)
                    .map(|server| server.status),
                server_name: server_name(server_id),
            })
        })
        .collect())
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    project: Project,
    Valid(form): Valid<StoreService>,
) -> laravel::Result<Redirect> {
    user.authorize(ProjectPolicy::update, &project).await?;

    let server = authorized_server(&user, form.server_id).await?;
    let server_id = server.as_ref().map(|server| server.id);
    let deploy_mode = new_deploy_mode(&form, server).await?;
    ensure_references_owned(
        &user,
        project.id,
        form.environment_id,
        form.git_provider_id,
        form.ssh_key_id,
        form.registry_id,
    )
    .await?;
    ensure_source_enabled(form.git_provider_id, None).await?;
    // New services stay on the chosen server; `Anywhere` has to be asked for.
    let swarm_target = form
        .swarm_target
        .or((deploy_mode == DeployMode::Swarm).then_some(SwarmTarget::Pinned));

    if let Err(error) = memory_limit(form.memory_limit.as_deref()) {
        invalid!(memory_limit => error);
    }
    if let Some(error) = form.compose_yaml.as_deref().and_then(compose_error) {
        invalid!(compose_yaml => error);
    }
    let sqld_node = form.sqld_node.as_deref().unwrap_or("primary");
    if form.kind == ServiceKind::Database && is_libsql(form.db_kind.as_deref(), form.image.as_deref()) {
        check_sqld(sqld_node, form.sqld_primary_url.as_deref())?;
    }
    if let Some(env_vars) = form.env_vars.as_deref()
        && let Err(error) = vault::check_references(user.id, env_vars).await
    {
        invalid!(env_vars => error);
    }

    let branch = form.branch.as_deref().unwrap_or("main");
    let build_type = form
        .build_type
        .as_deref()
        .or((form.kind == ServiceKind::App).then_some("RAILPACK"));
    let compose_type = form
        .compose_type
        .as_deref()
        .or((form.kind == ServiceKind::Compose).then_some("DOCKER-COMPOSE"));

    let service = create!(Service {
        project_id: project.id,
        environment_id: form.environment_id,
        server_id: server_id,
        deploy_mode: deploy_mode,
        swarm_target: swarm_target,
        name: &form.name,
        description: form.description.as_deref(),
        kind: form.kind,
        image: form.image.as_deref(),
        repo_url: form.repo_url.as_deref(),
        branch: branch,
        dockerfile_path: form.dockerfile_path.as_deref(),
        build_type: build_type,
        runtime: form.runtime.as_deref(),
        compose_yaml: form.compose_yaml.as_deref(),
        compose_type: compose_type,
        cpu_limit: form.cpu_limit.as_deref(),
        memory_limit: form.memory_limit.as_deref(),
        db_kind: form.db_kind.as_deref(),
        db_name: form.db_name.as_deref(),
        db_user: form.db_user.as_deref(),
        db_password_encrypted: form.db_password.as_deref(),
        git_provider_id: form.git_provider_id,
        ssh_key_id: form.ssh_key_id,
        registry_id: form.registry_id,
        install_command: form.install_command.as_deref(),
        build_command: form.build_command.as_deref(),
        start_command: form.start_command.as_deref(),
        auto_deploy: form.auto_deploy,
        port: form.port,
        domain: form.domain.as_deref(),
        env_vars_encrypted: form.env_vars.as_deref(),
        sqld_node: sqld_node,
        sqld_primary_url: form.sqld_primary_url.as_deref().filter(|url| !url.trim().is_empty()),
        enable_namespaces: form.enable_namespaces,
        status: ServiceStatus::Idle,
    })
    .await?;

    AuditRecorded::emit(
        &user,
        "service.created",
        "deployments",
        "service",
        Some(&form.name),
        None,
    )
    .await;

    // Apps and compose stacks are created empty and configured on the service page.
    let redirect = match service.kind {
        ServiceKind::App | ServiceKind::Compose => redirect!(show, &service),
        ServiceKind::Database => redirect!(projects::show, &project),
    };

    Ok(redirect.with("status", "Service created."))
}

pub async fn install_template(
    Authenticated(user): Authenticated<User>,
    project: Project,
    Valid(form): Valid<InstallTemplate>,
) -> laravel::Result<Redirect> {
    user.authorize(ProjectPolicy::update, &project).await?;

    let server = authorized_server(&user, form.server_id).await?;
    let server_id = server.as_ref().map(|server| server.id);
    let server_ip = server
        .as_ref()
        .and_then(public_ip::server_public_ip)
        .map(|ip| ip.to_string());
    ensure_references_owned(&user, project.id, form.environment_id, None, None, None).await?;

    let (compose_yaml, template_toml) = match form.compose_yaml {
        Some(yaml) => (yaml, form.template_toml.unwrap_or_default()),
        _ => {
            let files = templates::fetch_template_files(&form.template_id)
                .await
                .map_err(|error| {
                    ApiError::response(StatusCode::BAD_GATEWAY, "template_fetch_failed", error.to_string())
                })?;
            let toml = form.template_toml.unwrap_or(files.toml);
            (files.compose, toml)
        }
    };

    if let Some(error) = compose_error(&compose_yaml) {
        invalid!(compose_yaml => error);
    }

    let environment_name = match form.environment_id {
        Some(id) => Environment::query().find(id).await?.map(|environment| environment.name),
        None => None,
    };
    let options = ResolveOptions {
        server_ip: server_ip.as_deref(),
        project_name: Some(project.name.as_str()),
        environment: environment_name.as_deref(),
        overrides: form.variables,
    };
    let TemplateDefaults {
        env_vars,
        domain,
        port,
        domains,
        mounts,
    } = templates::defaults(&template_toml, &options);

    let declared = compose_service_names(&compose_yaml);
    if !compose_includes(&compose_yaml)
        && let Some(domain) = domains.iter().find(|domain| !declared.contains(&domain.service_name))
    {
        invalid!(template_toml => format!(
            "A domain points to `{}`, which the compose file does not declare.",
            domain.service_name
        ));
    }
    let mut targets = HashSet::new();
    for mount in &mounts {
        // `./a`, `a` and `.//a` are the same file.
        let target: Vec<&str> = mount
            .file_path
            .split('/')
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .collect();
        if !targets.insert(target) {
            invalid!(template_toml => format!("The template mounts `{}` more than once.", mount.file_path));
        }
    }

    let service = db::transaction(async |_| {
        let service = create!(Service {
            project_id: project.id,
            environment_id: form.environment_id,
            server_id: server_id,
            name: &form.name,
            description: form.description.as_deref(),
            kind: ServiceKind::Compose,
            branch: "main",
            compose_yaml: Some(compose_yaml.as_str()),
            compose_type: Some("DOCKER-COMPOSE"),
            template_id: Some(form.template_id.as_str()),
            template_logo: form.template_logo.as_deref(),
            auto_deploy: false,
            port: port,
            domain: domain.as_deref(),
            env_vars_encrypted: env_vars.as_deref(),
            status: ServiceStatus::Idle,
        })
        .await?;

        for template_domain in &domains {
            create!(ServiceDomain {
                service_id: service.id,
                host: template_domain.host.as_str(),
                path: template_domain.path.as_deref().unwrap_or("/"),
                port: i32::try_from(template_domain.port).unwrap_or(port).clamp(1, 65535),
                https: template_domain.https,
                certificate_type: template_domain.certificate_type,
                strip_path: template_domain.strip_path,
                internal_path: template_domain.internal_path.as_deref(),
                service_name: Some(template_domain.service_name.as_str()),
            })
            .await?;
        }

        for mount in &mounts {
            let name = mount.file_path.trim_start_matches("./");
            create!(ServiceMount {
                service_id: service.id,
                mount_type: "file",
                source: name,
                target: name,
                content: Some(mount.content.as_str()),
                read_only: true,
            })
            .await?;
        }

        Ok(service)
    })
    .await?;

    AuditRecorded::emit(
        &user,
        "service.created",
        "deployments",
        "service",
        Some(&form.name),
        None,
    )
    .await;

    if form.deploy {
        let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
        let deployment = actions::deployments::start(&user, &service, None).await?;
        return Ok(redirect!(projects::show, &project).with(
            "status",
            format!("Service created from template. Deployment #{} queued.", deployment.id),
        ));
    }

    Ok(redirect!(projects::show, &project).with("status", "Service created from template."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(mut form): Valid<UpdateService>,
) -> laravel::Result<Redirect> {
    let mut service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;

    authorized_server(&user, form.server_id.present().copied().flatten()).await?;
    ensure_references_owned(
        &user,
        service.project_id,
        form.environment_id.present().copied().flatten(),
        form.git_provider_id.present().copied().flatten(),
        form.ssh_key_id.present().copied().flatten(),
        form.registry_id.present().copied().flatten(),
    )
    .await?;
    ensure_source_enabled(
        form.git_provider_id
            .present()
            .copied()
            .flatten()
            .filter(|id| Some(*id) != service.git_provider_id),
        form.source_type
            .present()
            .and_then(Option::as_deref)
            .filter(|source| Some(*source) != service.source_type.as_deref()),
    )
    .await?;

    if let Sometimes::Present(replicas) = &mut form.replicas {
        if service.kind == ServiceKind::Database && u64::try_from(*replicas).is_ok_and(|n| n > MAX_DATABASE_REPLICAS) {
            invalid!(replicas => DATABASE_REPLICAS);
        }
        let ceiling = if service.on_swarm() || form.deploy_mode.present() == Some(&DeployMode::Swarm) {
            1000
        } else {
            10
        };
        *replicas = (*replicas).clamp(1, ceiling);
    }
    for value in [
        &mut form.healthcheck_interval,
        &mut form.healthcheck_timeout,
        &mut form.healthcheck_retries,
    ] {
        if let Sometimes::Present(value) = value {
            *value = (*value).max(1);
        }
    }
    validate_runtime(&form)?;
    validate_placement(&service, &form).await?;
    if let Some(env_vars) = form.env_vars.present().and_then(|value| value.as_deref())
        && let Err(error) = vault::check_references(user.id, env_vars).await
    {
        invalid!(env_vars => error);
    }
    validate_definition(&service, &form)?;
    validate_sqld(&service, &form)?;
    if form.clear_external_port == Some(true) {
        form.external_port = Sometimes::Present(None);
    }

    let branch = match form.branch.present() {
        Some(branch) => branch.clone().unwrap_or_else(|| "main".to_string()),
        None => service.branch.clone(),
    };

    let swarm_settings = match form.server_id.present() {
        Some(server_id) => settings_on(&service, *server_id).await?,
        None => service.swarm_settings.clone(),
    };

    let before = service.clone();
    let leaving = old_host(&before, &form).await?;
    if leaving.is_some() {
        ensure_idle(before.id).await?;
    }
    update!(service {
        branch: branch,
        swarm_settings: swarm_settings,
        ..&form
    })
    .await?;
    let cleanup = match &leaving {
        Some(server) => Some(retire(&before, &mut service, server).await?),
        None => None,
    };
    if let Some(previous) = before.server_id.filter(|id| Some(*id) != service.server_id) {
        actions::services::forget_routes(service.id, previous).await?;
    }

    if let Some(password) = form.db_password.as_deref() {
        update!(service {
            db_password_encrypted: Some(password),
        })
        .await?;
    }

    AuditRecorded::emit_changed(
        &user,
        "service.updated",
        "deployments",
        "service",
        Some(&service.name),
        None,
        AuditChange::between(&before, &service).await,
    )
    .await;

    let status = match cleanup {
        Some(note) => format!("Service updated. {note}"),
        None => "Service updated.".to_string(),
    };
    Ok(redirect!(show, &service).with("status", status))
}

/// The server whose container or stack would be orphaned by this change of mode or server. A stack
/// moving within one cluster keeps its name, so the next deploy updates it in place.
async fn old_host(before: &Service, form: &UpdateService) -> laravel::Result<Option<Server>> {
    let mode = form.deploy_mode.present().copied().unwrap_or(before.deploy_mode);
    let server_id = form.server_id.present().copied().unwrap_or(before.server_id);
    let mode_changed = mode != before.deploy_mode && before.kind != ServiceKind::Compose;
    let moved = server_id != before.server_id;
    let Some(previous) = before.server_id.filter(|_| mode_changed || moved) else {
        return Ok(None);
    };
    let deployed = before.status != ServiceStatus::Idle
        || before.last_deployed_at.is_some()
        || Deployment::query()
            .filter(Deployment::service_id.eq(before.id))
            .exists()
            .await?;
    if !deployed {
        return Ok(None);
    }
    let Some(server) = Server::find(previous).await? else {
        return Ok(None);
    };
    if !mode_changed && before.runs_on_cluster() {
        let next = match server_id {
            Some(id) => Server::find(id).await?,
            None => None,
        };
        let same_cluster = server.swarm_cluster_id.is_some()
            && next.is_some_and(|next| next.swarm_cluster_id == server.swarm_cluster_id);
        if same_cluster {
            return Ok(None);
        }
    }
    Ok(Some(server))
}

async fn ensure_idle(service_id: u64) -> laravel::Result<()> {
    let active = Deployment::query()
        .filter(Deployment::service_id.eq(service_id))
        .filter(Deployment::status.is_in(DeploymentStatus::ACTIVE))
        .exists()
        .await?;
    if active {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "deployment_active",
            "A deployment is in progress. Cancel it or wait before changing the server or deploy mode.",
        ));
    }
    Ok(())
}

/// Takes the workload off the old host and reports what happened. The change is saved either way,
/// so a lost server does not trap its services.
async fn retire(before: &Service, service: &mut Service, server: &Server) -> laravel::Result<String> {
    let name = &server.name;
    let removed = cache::lock(&operation_lock(before.id), 10.minutes())?
        .get(async || Ok(retire_from_host(before, server).await))
        .await?
        .unwrap_or_else(|| Err("another operation is in progress".to_string()));
    match removed {
        Ok(()) => {
            update!(service {
                status: ServiceStatus::Idle,
            })
            .await?;
            Ok(format!(
                "The old deployment on {name} was removed and its data kept there. Deploy to start it again."
            ))
        }
        Err(error) => Ok(format!(
            "Warning: the old deployment on {name} could not be removed and may still be running: {error}"
        )),
    }
}

/// The Swarm settings for a service moving to `server_id`: a pin names a node of one cluster, so it
/// would leave the service unschedulable in another.
async fn settings_on(service: &Service, server_id: Option<u64>) -> laravel::Result<Option<String>> {
    let unchanged = service.swarm_settings.clone();
    let (Some(from), Some(to)) = (service.server_id, server_id) else {
        return Ok(unchanged);
    };
    let Ok(mut settings) = service.swarm() else {
        return Ok(unchanged);
    };
    if from == to || settings.pinned_node.is_none() {
        return Ok(unchanged);
    }
    let from = Server::find(from).await?.and_then(|server| server.swarm_cluster_id);
    let to = Server::find(to).await?.and_then(|server| server.swarm_cluster_id);
    if from.is_some() && from == to {
        return Ok(unchanged);
    }
    settings.pinned_node = None;
    Ok(Some(settings.to_json()))
}

/// Judges only a changed mode, target or server, so an older combination does not block other
/// saves. Refused here rather than at the first deploy.
async fn validate_placement(service: &Service, form: &UpdateService) -> laravel::Result<()> {
    let mode = form.deploy_mode.present().copied().unwrap_or(service.deploy_mode);
    let target = form.swarm_target.present().copied().unwrap_or(service.swarm_target);
    let server_id = form.server_id.present().copied().unwrap_or(service.server_id);
    let kind = form.kind.present().copied().unwrap_or(service.kind);
    let libsql = |kind: &Option<String>, image: &Option<String>| is_libsql(kind.as_deref(), image.as_deref());
    let now_libsql = libsql(
        form.db_kind.present().unwrap_or(&service.db_kind),
        form.image.present().unwrap_or(&service.image),
    );

    let to_swarm = mode == DeployMode::Swarm && !service.on_swarm();
    let new_target = target.filter(|_| target != service.swarm_target);
    let became_libsql = now_libsql && !libsql(&service.db_kind, &service.image);
    let moved = server_id != service.server_id;
    check_swarm_choice(
        kind,
        now_libsql,
        (to_swarm || (became_libsql && mode == DeployMode::Swarm)).then_some(DeployMode::Swarm),
        new_target,
    )?;
    if new_target.is_some() && mode != DeployMode::Swarm {
        invalid!(swarm_target => "A target only applies to Swarm services.");
    }
    if !(to_swarm || moved || mode != service.deploy_mode || target != service.swarm_target) {
        return Ok(());
    }

    let Some(server_id) = server_id else {
        if to_swarm || new_target.is_some() {
            invalid!(deploy_mode => "Pick a server before choosing Swarm.");
        }
        return Ok(());
    };
    let server = Server::find_or_fail(server_id).await?;
    if to_swarm || new_target.is_some() {
        ensure_swarm(&server).await?;
    }
    if let Some(target) = new_target {
        check_target(target, &server)?;
    }
    if let Some(message) = service.stranded_data(mode, target, &server).await? {
        return Err(ApiError::response(StatusCode::CONFLICT, "data_elsewhere", message));
    }
    Ok(())
}

/// Only what the request changes, so an old bad value does not block unrelated saves.
fn validate_definition(service: &Service, form: &UpdateService) -> laravel::Result<()> {
    let changed = |sent: &Sometimes<Option<String>>, stored: &Option<String>| {
        sent.present()
            .cloned()
            .flatten()
            .filter(|value| Some(value) != stored.as_ref())
    };
    if let Err(error) = memory_limit(changed(&form.memory_limit, &service.memory_limit).as_deref()) {
        invalid!(memory_limit => error);
    }
    if let Err(error) = memory_limit(changed(&form.memory_reservation, &service.memory_reservation).as_deref()) {
        invalid!(memory_reservation => error);
    }
    if let Some(error) = changed(&form.compose_yaml, &service.compose_yaml)
        .as_deref()
        .and_then(compose_error)
    {
        invalid!(compose_yaml => error);
    }
    Ok(())
}

/// A replica needs its primary and nothing else follows one, judged on the values after the save.
fn validate_sqld(service: &Service, form: &UpdateService) -> laravel::Result<()> {
    let kind = match form.db_kind.present() {
        Some(kind) => kind.as_deref(),
        None => service.db_kind.as_deref(),
    };
    let image = match form.image.present() {
        Some(image) => image.as_deref(),
        None => service.image.as_deref(),
    };
    if service.kind != ServiceKind::Database || !is_libsql(kind, image) {
        return Ok(());
    }
    let node = form.sqld_node.present().unwrap_or(&service.sqld_node);
    let primary_url = match form.sqld_primary_url.present() {
        Some(url) => url.as_deref(),
        None => service.sqld_primary_url.as_deref(),
    };
    check_sqld(node, primary_url)
}

fn check_sqld(node: &str, primary_url: Option<&str>) -> laravel::Result<()> {
    match sqld_error(node, primary_url) {
        Some(("sqld_node", error)) => invalid!(sqld_node => error),
        Some((_, error)) => invalid!(sqld_primary_url => error),
        None => Ok(()),
    }
}

fn is_libsql(db_kind: Option<&str>, image: Option<&str>) -> bool {
    db_kind
        .filter(|kind| !kind.is_empty())
        .or(image)
        .is_some_and(|kind| kind.to_ascii_lowercase().contains("libsql"))
}

/// Refused here rather than at the next deploy.
fn validate_runtime(form: &UpdateService) -> laravel::Result<()> {
    let text = |value: &Sometimes<Option<String>>| value.present().cloned().flatten().unwrap_or_default();
    let policy = text(&form.restart_policy);
    if !policy.is_empty() && !RESTART_POLICIES.contains(&policy.as_str()) {
        invalid!(restart_policy => "Unknown restart policy.");
    }
    let driver = text(&form.log_driver);
    if !driver.is_empty() && !LOG_DRIVERS.contains(&driver.as_str()) {
        invalid!(log_driver => "Unknown log driver.");
    }
    if let Some(Some(seconds)) = form.stop_grace_period.present()
        && !(0..=3600).contains(seconds)
    {
        invalid!(stop_grace_period => "Stop grace period must be between 0 and 3600 seconds.");
    }
    if let Err(error) = parse_labels(&text(&form.container_labels)) {
        invalid!(container_labels => error);
    }
    if let Err(error) = parse_networks(&text(&form.custom_networks)) {
        invalid!(custom_networks => error);
    }
    Ok(())
}

pub async fn stop(Authenticated(user): Authenticated<User>, service: Service) -> laravel::Result<Redirect> {
    let (mut service, executor) = load_authorized_service(&user, service.id, ServicePolicy::update).await?;
    operate_container(
        &mut service,
        &executor,
        ContainerOperation::Stop,
        ServiceStatus::Stopped,
    )
    .await?;

    AuditRecorded::emit(
        &user,
        "service.stopped",
        "deployments",
        "service",
        Some(&service.name),
        None,
    )
    .await;

    Ok(redirect!(show, &service).with("status", "Service stopped."))
}

pub async fn restart(Authenticated(user): Authenticated<User>, service: Service) -> laravel::Result<Redirect> {
    let (mut service, executor) = load_authorized_service(&user, service.id, ServicePolicy::update).await?;
    operate_container(
        &mut service,
        &executor,
        ContainerOperation::Restart,
        ServiceStatus::Running,
    )
    .await?;

    AuditRecorded::emit(
        &user,
        "service.restarted",
        "deployments",
        "service",
        Some(&service.name),
        None,
    )
    .await;

    Ok(Redirect::back().with("status", "Service restarted."))
}

pub async fn rotate_webhook(
    Authenticated(user): Authenticated<User>,
    service: Service,
) -> laravel::Result<Json<RotateWebhookResponse>> {
    let mut service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;

    let token = format!("whk_{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let before = service.clone();
    update!(service {
        webhook_token_encrypted: Some(token.as_str()),
    })
    .await?;

    AuditRecorded::emit_changed(
        &user,
        "service.webhook_rotated",
        "deployments",
        "service",
        Some(&service.name),
        None,
        AuditChange::between(&before, &service).await,
    )
    .await;

    Ok(Json(RotateWebhookResponse { token }))
}

/// Decrypted env vars and database password, fetched only when the user opens or reveals them.
pub async fn secrets(
    Authenticated(user): Authenticated<User>,
    service: Service,
) -> laravel::Result<Json<ServiceSecrets>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;

    Ok(Json(ServiceSecrets {
        env_vars: service
            .env_vars_encrypted
            .as_ref()
            .map(|value| value.to_string())
            .unwrap_or_default(),
        db_password: service
            .db_password_encrypted
            .as_ref()
            .map(|value| value.to_string())
            .unwrap_or_default(),
    }))
}

pub async fn clear_deployments(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ClearDeploymentsQuery>,
) -> laravel::Result<Redirect> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;

    let active = Deployment::query()
        .filter(Deployment::service_id.eq(service.id) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
        .get()
        .await?;
    let force = query.force.unwrap_or(false);
    let mut history = Deployment::query().filter(Deployment::service_id.eq(service.id));
    if force {
        for deployment in &active {
            actions::deployments::cancel(&user, &service, deployment.id).await?;
        }
    } else {
        history = history.filter(!Deployment::status.is_in(DeploymentStatus::ACTIVE));
    }
    let deleted = history.delete().await?;
    let skipped = if force { 0 } else { active.len() };

    DashboardInvalidated::new(user.id, DashboardScope::Deployments, None)
        .for_project(service.project_id)
        .for_service(service.id)
        .after_commit()
        .await;

    AuditRecorded::emit(
        &user,
        "service.deployments_cleared",
        "deployments",
        "service",
        Some(&service.name),
        Some(&format!("{deleted} deleted, {skipped} active kept")),
    )
    .await;

    let status = match skipped {
        0 => format!("Deployment history cleared ({deleted} deleted)."),
        _ => format!("Deployment history cleared ({deleted} deleted, {skipped} active kept)."),
    };
    Ok(redirect!(show, &service).with("status", status))
}

/// The output of one member of a compose stack, looked up among the stack's own so a request cannot
/// name any other container on the host.
async fn member_logs(docker: &DockerCli, stack: &ComposePlan, member: &str) -> laravel::Result<String> {
    let failed = |error| remote_failed("logs", error);
    let gone = || {
        ApiError::response(
            StatusCode::NOT_FOUND,
            "container_not_found",
            "That container is no longer part of this stack.",
        )
    };

    if stack.stack {
        let name = format!("{}_{member}", stack.project);
        if !stack_services(docker, &stack.project)
            .await
            .map_err(failed)?
            .contains(&name)
        {
            return Err(gone());
        }
        let out = docker.services().logs(name).tail("200").run().await.map_err(failed)?;
        return Ok(out.stdout + &out.stderr);
    }

    let listed = docker
        .containers()
        .ps()
        .all()
        .filter(ContainerFilter::Label(
            "com.docker.compose.project".into(),
            stack.project.clone(),
        ))
        .format("{{.Names}}")
        .run()
        .await
        .map_err(failed)?;
    if !listed.stdout.lines().any(|name| name.trim() == member) {
        return Err(gone());
    }
    docker.container(member).logs().tail(200).output().await.map_err(failed)
}

async fn backup_runs_with_output(runs: Vec<ServiceBackupRun>) -> Vec<serde_json::Value> {
    let mut values = Vec::with_capacity(runs.len());
    for run in &runs {
        values.push(log_files::embed(run, "output", run.log_path.as_deref()).await);
    }
    values
}

pub async fn logs(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerLogsQuery>,
) -> laravel::Result<Json<ContainerLogsResponse>> {
    let (service, executor) = load_authorized_service(&user, service.id, ServicePolicy::view).await?;
    let logs = container_logs(&service, &executor, &query).await?;

    Ok(Json(ContainerLogsResponse { logs }))
}

/// The last 200 lines, unmasked.
pub(crate) async fn container_logs(
    service: &Service,
    executor: &ServerExecutor,
    query: &ContainerLogsQuery,
) -> laravel::Result<String> {
    let docker = executor.docker(CONTAINER_TIMEOUT);
    if service.on_swarm() && service.kind != ServiceKind::Compose {
        let name = format!("{}_app", crate::services::deploy::swarm::stack_name(service.id as i64));
        let logs = service_logs(&docker, &name, 200)
            .await
            .map_err(|error| remote_failed("service logs", error))?;
        let logs = match query.replica.as_deref().filter(|replica| !replica.is_empty()) {
            Some(replica) => replica_lines(&logs, replica),
            None => logs,
        };
        return Ok(logs);
    }
    // `output` joins stdout with stderr, where `docker logs` replays the container's own stderr.
    let logs = if service.kind == ServiceKind::Compose {
        let stack = stack(service)?;
        if let Some(member) = &query.container {
            let logs = member_logs(&docker, &stack, member).await?;
            return Ok(logs);
        }
        if stack.stack {
            stack_logs(&docker, &stack.project, 200).await
        } else {
            let compose = docker.compose();
            let logs = compose.logs_all().project(stack.project).file(stack.file);
            let logs = logs.env_file(stack.env_path).no_color().tail(200);
            logs.output().await.map(|out| out.stdout + &out.stderr)
        }
    } else {
        let container = docker.container(container_name(service.id));
        container.logs().tail(200).output().await
    }
    .map_err(|error| remote_failed("logs", error))?;

    Ok(logs)
}

/// `target` is a compose service already checked against the stack's compose file.
async fn resolve_terminal_container(
    service: &Service,
    target: Option<&str>,
    executor: &ServerExecutor,
) -> laravel::Result<String> {
    let recorded = service.container_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(id) = recorded.filter(|_| target.is_none()) {
        if id.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ApiError::response(
                StatusCode::BAD_REQUEST,
                "invalid_container",
                "Invalid container identifier.",
            ));
        }
        return Ok(id.to_string());
    }

    if service.kind == ServiceKind::Compose {
        let stack = stack(service)?;
        let docker = executor.docker(CONTAINER_TIMEOUT);
        let compose = docker.compose();
        let mut ps = compose
            .ps()
            .project(stack.project)
            .file(stack.file)
            .env_file(stack.env_path)
            .quiet();
        if let Some(name) = target {
            ps = ps.service(name);
        }
        let output = ps.run().await.map_err(|error| remote_failed("compose ps", error))?;
        let first = output
            .stdout
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string);
        return first.ok_or_else(|| {
            ApiError::response(
                StatusCode::CONFLICT,
                "container_not_running",
                match target {
                    Some(name) => format!("No running container found for compose service `{name}`."),
                    None => "No running container found for this compose service.".to_string(),
                },
            )
        });
    }

    Ok(container_name(service.id))
}

/// A stopped or missing container cannot take a shell; say so instead of failing inside the session setup.
async fn ensure_container_running(executor: &ServerExecutor, container: &str) -> laravel::Result<()> {
    let not_running = || {
        ApiError::response(
            StatusCode::CONFLICT,
            "container_not_running",
            "The container is not running. Deploy or restart the service to open a terminal.",
        )
    };
    match executor
        .docker(CONTAINER_TIMEOUT)
        .containers()
        .inspect_raw(container)
        .await
    {
        Ok(state) if state["State"]["Running"] == true => Ok(()),
        Ok(_) => Err(not_running()),
        Err(error) if error.to_string().contains("No such") => Err(not_running()),
        Err(error) => Err(ApiError::response(
            StatusCode::BAD_GATEWAY,
            "remote_failed",
            format!("docker inspect failed: {error}"),
        )),
    }
}

/// task -> node -> panel server, and the task's container name on that node.
async fn resolve_swarm_terminal(
    user: &User,
    service: &Service,
    server: &Server,
    component: Option<&str>,
    task_id: Option<&str>,
) -> laravel::Result<(Server, String)> {
    let conflict = |code: &'static str, message: String| ApiError::response(StatusCode::CONFLICT, code, message);
    let remote = |message: String| ApiError::response(StatusCode::BAD_GATEWAY, "remote_failed", message);
    if let Some(id) = task_id
        && !id.chars().all(|c| c.is_ascii_alphanumeric())
    {
        invalid!(task_id => "Invalid task id.");
    }
    let location = task_location(service, server, component, task_id)
        .await
        .map_err(|error| match error {
            LocationError::Unavailable(message) => host_unavailable(&message),
            LocationError::Remote(message) => remote(message),
            LocationError::NotRunning => conflict(
                "container_not_running",
                "No running task of this service was found.".into(),
            ),
            LocationError::Unregistered(node) => conflict(
                "node_not_registered",
                format!("Add node {node} as a server to open a shell in its containers."),
            ),
        })?;
    let node = location.server.clone();
    user.authorize(ServerPolicy::update, &node).await?;
    servers::authorized_key(user, &node).await?;

    let executor = ServerExecutor::new(&node).map_err(|error| host_unavailable(&error))?;
    let container = location
        .container(&executor, service)
        .await
        .map_err(remote)?
        .ok_or_else(|| {
            conflict(
                "container_not_running",
                format!("The task is not running on {} yet.", node.name),
            )
        })?;
    Ok((node, container))
}

pub async fn terminal_open(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<OpenTerminalInput>,
) -> laravel::Result<(StatusCode, Json<serde_json::Value>)> {
    let service = Service::query()
        .with((Service::project, Service::server))
        .find_or_fail(service.id)
        .await?;
    user.authorize(ServicePolicy::update, &service).await?;

    let server = service
        .server
        .try_loaded()
        .and_then(|s| s.as_ref())
        .ok_or_else(|| host_unavailable("Service has no server assigned."))?;
    user.authorize(ServerPolicy::update, server).await?;

    servers::authorized_key(&user, server).await?;

    let target = form.service_name.as_deref().filter(|name| !name.is_empty());
    if let Some(name) = target {
        if service.kind != ServiceKind::Compose {
            invalid!(service_name => "Only compose stacks have services to choose from.");
        }
        let declared = compose_service_names(service.compose_yaml.as_deref().unwrap_or_default());
        if !declared.iter().any(|declared| declared == name) {
            invalid!(service_name => "This stack's compose file has no such service.");
        }
    }

    // A Swarm task lives on one node: the shell opens through that node's own server.
    let node_server;
    let (server, container) = if runs_tasks(&service) {
        let (node, container) =
            resolve_swarm_terminal(&user, &service, server, target, form.task_id.as_deref()).await?;
        node_server = node;
        (&node_server, container)
    } else {
        let executor = ServerExecutor::new(server).map_err(|error| host_unavailable(&error))?;
        let container = resolve_terminal_container(&service, target, &executor).await?;
        if service.kind != ServiceKind::Compose {
            ensure_container_running(&executor, &container).await?;
        }
        (server, container)
    };
    let cols = form.cols.unwrap_or(100);
    let rows = form.rows.unwrap_or(28);

    match terminal::open_container_session(server, &container, user.id, cols, rows, form.shell.as_deref()).await {
        Ok((ticket, ws_port)) => Ok((
            StatusCode::OK,
            Json(serde_json::json!({ "ticket": ticket, "ws_port": ws_port })),
        )),
        Err(err) => Err(ApiError::response(StatusCode::BAD_GATEWAY, "terminal_failed", err)),
    }
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<DeleteServiceQuery>,
) -> laravel::Result<Redirect> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::delete, &service).await?;
    let project_id = service.project_id;
    let svc_name = service.name.clone();

    let warnings = match actions::services::delete(service, query.remove_volumes.unwrap_or(false)).await? {
        Ok(warnings) => warnings,
        Err(reason) => return Ok(Redirect::back().with("status", format!("Delete failed: {reason}"))),
    };

    AuditRecorded::emit(
        &user,
        "service.deleted",
        "deployments",
        "service",
        Some(&svc_name),
        None,
    )
    .await;

    let status = if warnings.is_empty() {
        "Service deleted.".to_string()
    } else {
        format!("Service deleted, but cleanup was incomplete: {}", warnings.join("; "))
    };
    Ok(redirect!(projects::show, project_id).with("status", status))
}
