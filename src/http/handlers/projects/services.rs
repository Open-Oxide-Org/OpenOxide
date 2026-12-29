use std::collections::HashSet;

use laravel::auth::Authenticated;
use laravel::db;
use laravel::http::StatusCode;
use laravel::http::{Json, Query};
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::{Sometimes, invalid};

use crate::actions;
use crate::actions::services::{
    CONTAINER_TIMEOUT, NewService, authorized_server, ensure_references_owned, executor_for, host_unavailable,
    remote_failed, stack,
};
pub(crate) use crate::actions::services::{ContainerOperation, operate_container};
use crate::actions::services::{DeleteMode, DeleteRefusal};
use crate::actions::terminal_audit::{self, TerminalTarget};
use crate::events::{AuditRecorded, AuditResource, DashboardInvalidated, DashboardScope};
use crate::http::dto::deletion::{DeleteTarget, UNREACHABLE_DELETE, UnreachableDelete};
use crate::http::dto::deployments::ClearDeploymentsQuery;
use crate::http::dto::errors::ApiError;
use crate::http::dto::git_providers::SshKeyOption;
use crate::http::dto::servers::OpenTerminalInput;
use crate::http::dto::services::{
    ContainerLogsQuery, ContainerLogsResponse, DeleteServiceQuery, DependencyDirection, InstallTemplate,
    RotateWebhookResponse, ServiceDependency, ServiceSecrets, ServiceSibling, ServiceView, StoreService, UpdateService,
};
use crate::http::handlers::{projects, servers};
use crate::jobs::deploy_service::{ComposePlan, compose_service_names, container_name};
use crate::models::{
    AuditChange, Deployment, DeploymentStatus, Destination, Environment, GitProvider, Project, ProjectPolicy, Registry,
    Schedule, Server, ServerPolicy, Service, ServiceBackup, ServiceBackupRun, ServiceDomain, ServiceKind, ServiceMount,
    ServicePatch, ServicePolicy, ServicePort, ServiceRedirect, ServiceSecurity, ServiceStatus, SshKey, User, Workspace,
};
use crate::services::deploy::swarm::task_location::{LocationError, runs_tasks, task_location};
use crate::services::deploy::{compose_error, compose_includes, replica_lines, service_logs, stack_services};
use crate::services::log_files;
use crate::services::server;
use crate::services::server::executor::ServerExecutor;
use crate::services::studio;
use crate::services::templates::{self, ResolveOptions, TemplateDefaults};
use crate::services::terminal;
use crate::services::topology;
use os::docker::DockerCli;
use os::docker::query::filter::ContainerFilter;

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
    let executor = executor_for(&service).await?;

    Ok((service, executor))
}

async fn authorize_operation(user: &User, service_id: u64) -> laravel::Result<()> {
    let service = Service::query().with(Service::project).find_or_fail(service_id).await?;
    user.authorize(ServicePolicy::update, &service).await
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
        patches,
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
        ServicePatch::query()
            .filter(ServicePatch::service_id.eq(service.id))
            .order_by(ServicePatch::path.asc())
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
        ServiceKind::Compose => studio::targets::pasted_compose(&service).map(|yaml| {
            let env = service.env_vars_encrypted.as_ref().map(|vars| vars.as_str());
            studio::targets::compose_targets(yaml, env.unwrap_or_default())
        }),
        _ => Some(
            studio::targets::linked_databases(&service, &project, &environments, &servers)
                .await?
                .into_iter()
                .map(|link| link.target)
                .collect(),
        ),
    };
    let project_services = project.services().get().await?;
    // Their containers may be on any node, so the page reads their state from the tasks.
    let cluster_services: Vec<u64> = project_services
        .iter()
        .filter(|sibling| runs_tasks(sibling))
        .map(|sibling| sibling.id)
        .collect();
    let mut siblings: Vec<ServiceSibling> = project_services
        .into_iter()
        .filter(|sibling| sibling.environment_id == service.environment_id)
        .map(ServiceSibling::from)
        .collect();
    siblings.sort_by_cached_key(|sibling| sibling.name.to_lowercase());
    let takes_patches = service.takes_patches();
    let service_view = ServiceView::new(service, &servers);
    let servers = servers
        .into_iter()
        .map(|server| {
            let mut value = serde_json::to_value(&server).unwrap_or_default();
            value["public_ip"] = serde_json::json!(server::public_ip::server_public_ip(&server));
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
            patches => patches,
            takesPatches => takes_patches,
            redirects => redirects,
            securities => securities,
            backups => log_files::embed_each(&backups, "last_output", |b| b.log_path.as_deref()).await,
            backupRuns => log_files::embed_each(&backup_runs, "output", |run| run.log_path.as_deref()).await,
            deployments => crate::http::handlers::deployments::with_logs(deployments).await,
            schedules => log_files::embed_each(&schedules, "last_output", |s| s.log_path.as_deref()).await,
            dependencies => dependencies,
            clusterServices => cluster_services,
            siblings => siblings,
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

    let new = NewService {
        definition: form,
        settings: None,
        request_id: None,
    };
    let service = actions::services::create(&user, &project, new).await?;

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
        .and_then(server::public_ip::server_public_ip)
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

    AuditRecorded::on(&user, "service.created", (AuditResource::Service, &form.name)).await;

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
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;

    // The settings form keeps its numbers in range rather than rejecting the whole save.
    let ceiling = actions::services::replica_ceiling(&service, &form);
    if let Sometimes::Present(replicas) = &mut form.replicas {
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
    let saved = actions::services::update(&user, service, form).await?;

    let status = match saved.note {
        Some(note) => format!("Service updated. {note}"),
        None => "Service updated.".to_string(),
    };
    Ok(redirect!(show, &saved.service).with("status", status))
}

pub async fn stop(Authenticated(user): Authenticated<User>, service: Service) -> laravel::Result<Redirect> {
    authorize_operation(&user, service.id).await?;
    let service = actions::services::stop(&user, service.id).await?;

    Ok(redirect!(show, &service).with("status", "Service stopped."))
}

pub async fn restart(Authenticated(user): Authenticated<User>, service: Service) -> laravel::Result<Redirect> {
    authorize_operation(&user, service.id).await?;
    let status = match actions::services::restart(&user, service.id).await? {
        Some(notice) => format!("Service restarted. {notice}"),
        None => "Service restarted.".to_string(),
    };

    Ok(Redirect::back().with("status", status))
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

    AuditRecorded::on(&user, "service.webhook_rotated", &service)
        .changes(AuditChange::between(&before, &service).await)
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

    AuditRecorded::on(&user, "service.deployments_cleared", &service)
        .detail(&format!("{deleted} deleted, {skipped} active kept"))
        .await;

    let status = match skipped {
        0 => format!("Deployment history cleared ({deleted} deleted)."),
        _ => format!("Deployment history cleared ({deleted} deleted, {skipped} active kept)."),
    };
    Ok(redirect!(show, &service).with("status", status))
}

const LOG_TAIL: usize = 200;
const MAX_LOG_TAIL: usize = 2000;

/// What a logs request names on the host.
pub(super) enum LogTarget {
    /// The Swarm service of an app, which may be narrowed to one replica.
    SwarmApp(String),
    SwarmServices(Vec<String>),
    Container(String),
    Project(Box<ComposePlan>),
}

/// One member of a compose stack, looked up among the stack's own so a request cannot name any
/// other container on the host.
async fn member_target(docker: &DockerCli, stack: &ComposePlan, member: &str) -> laravel::Result<LogTarget> {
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
        return Ok(LogTarget::SwarmServices(vec![name]));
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
    Ok(LogTarget::Container(member.to_owned()))
}

pub(super) async fn log_target(
    service: &Service,
    docker: &DockerCli,
    query: &ContainerLogsQuery,
) -> laravel::Result<LogTarget> {
    if service.on_swarm() && service.kind != ServiceKind::Compose {
        let name = format!("{}_app", crate::services::deploy::swarm::stack_name(service.id as i64));
        return Ok(LogTarget::SwarmApp(name));
    }
    if service.kind != ServiceKind::Compose {
        return Ok(LogTarget::Container(container_name(service.id)));
    }
    let stack = stack(service)?;
    if let Some(member) = &query.container {
        return member_target(docker, &stack, member).await;
    }
    if !stack.stack {
        return Ok(LogTarget::Project(Box::new(stack)));
    }
    let services = stack_services(docker, &stack.project)
        .await
        .map_err(|error| remote_failed("logs", error))?;
    Ok(LogTarget::SwarmServices(services))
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
    let tail = query.tail.map_or(LOG_TAIL, |tail| tail.clamp(1, MAX_LOG_TAIL));
    let failed = |error| remote_failed("logs", error);

    // `output` joins stdout with stderr, where `docker logs` replays the container's own stderr.
    match log_target(service, &docker, query).await? {
        LogTarget::SwarmApp(name) => {
            let logs = service_logs(&docker, &name, tail)
                .await
                .map_err(|error| remote_failed("service logs", error))?;
            Ok(match query.replica.as_deref().filter(|replica| !replica.is_empty()) {
                Some(replica) => replica_lines(&logs, replica),
                None => logs,
            })
        }
        LogTarget::SwarmServices(names) => {
            let mut logs = String::new();
            for name in names {
                let out = docker
                    .services()
                    .logs(name)
                    .tail(tail.to_string())
                    .run()
                    .await
                    .map_err(failed)?;
                logs.push_str(&out.stdout);
                logs.push_str(&out.stderr);
            }
            Ok(logs)
        }
        LogTarget::Container(name) => docker.container(name).logs().tail(tail).output().await.map_err(failed),
        LogTarget::Project(stack) => {
            let compose = docker.compose();
            let logs = compose.logs_all().project(stack.project).file(stack.file);
            let logs = logs.env_file(stack.env_path).no_color().tail(tail);
            logs.output().await.map(|out| out.stdout + &out.stderr).map_err(failed)
        }
    }
}

/// `target` is a compose service already checked against the stack's compose file.
pub(super) async fn resolve_terminal_container(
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

    let opened = terminal::open_container_session(server, &container, user.id, cols, rows, form.shell.as_deref()).await;
    let error = opened.as_ref().err().map(String::as_str);
    let target = TerminalTarget::ServiceContainer(&service, &container);
    terminal_audit::record(&user, server, target, error).await;

    match opened {
        Ok((ticket, ws_port)) => {
            let transport = terminal::transport_of(&ticket);
            let body = serde_json::json!({ "ticket": ticket, "ws_port": ws_port, "transport": transport });
            Ok((StatusCode::OK, Json(body)))
        }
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

    let remove_volumes = query.remove_volumes.unwrap_or(false);
    let service_id = service.id;
    let mode = DeleteMode::from_force(query.force.unwrap_or(false));
    let deleted = match actions::services::destroy(&user, service, remove_volumes, mode).await? {
        Ok(deleted) => deleted,
        Err(refusal) => {
            let back = Redirect::back().with("status", format!("Delete failed: {refusal}"));
            return Ok(match refusal {
                DeleteRefusal::HostUnreachable { .. } => back.with(
                    UNREACHABLE_DELETE,
                    UnreachableDelete::now(DeleteTarget::Service, service_id),
                ),
                _ => back,
            });
        }
    };

    let warnings = deleted.warnings.join("; ");
    let status = if deleted.skipped_host.is_some() {
        format!("Service deleted from the panel only. {warnings}")
    } else if warnings.is_empty() {
        "Service deleted.".to_string()
    } else {
        format!("Service deleted, but cleanup was incomplete: {warnings}")
    };
    Ok(redirect!(projects::show, project_id).with("status", status))
}
