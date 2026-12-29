use std::collections::{HashMap, HashSet};

use laravel::auth::Authenticated;
use laravel::http::Query;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde::Serialize;

pub mod analytics_syncs;
pub mod backup_objects;
pub mod backup_restores;
pub mod db_studio;
pub mod db_studio_objects;
pub mod db_studio_truncations;
pub mod environment_variables;
pub mod environments;
pub mod service_analytics;
pub mod service_bulk_actions;
pub mod service_database_metrics;
pub mod service_database_queries;
pub mod service_domain_certificates;
pub mod service_domain_validations;
pub mod service_domain_zone_syncs;
pub mod service_domain_zones;
pub mod service_drops;
pub mod service_file_contents;
pub mod service_file_directories;
pub mod service_file_downloads;
pub mod service_file_renames;
pub mod service_file_uploads;
pub mod service_files;
pub mod service_links;
pub mod service_log_streams;
pub mod service_patch_states;
pub mod service_patches;
pub mod service_resources;
pub mod service_scalings;
pub mod service_source_file_contents;
pub mod service_source_files;
pub mod service_swarm;
pub mod service_swarm_rollbacks;
pub mod service_swarm_tasks;
pub mod services;

use crate::actions;
use crate::actions::services::{DeleteMode, DeleteRefusal};
use crate::http::dto::api::projects::DeleteProjectQuery;
use crate::http::dto::deletion::{DeleteTarget, UNREACHABLE_DELETE, UnreachableDelete};
use crate::http::dto::environments::EnvironmentView;
use crate::http::dto::projects::{ProjectCardView, SaveProject, ServiceSummary};
use crate::http::dto::services::ServiceView;
use crate::models::{
    Deployment, DeploymentStatus, Environment, GitProvider, Project, ProjectPolicy, Registry, Server, ServerStatus,
    Service, Tag, User, VaultProvider, Workspace,
};
use crate::services::topology;

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    let (projects, tags) = tokio::try_join!(
        Project::query()
            .filter(crate::in_workspace!(Project, scope))
            .with(Project::tags)
            .with_count(Project::services)
            .with_count(Project::environments)
            .order_by(Project::id.desc())
            .get(),
        Tag::query()
            .filter(crate::in_workspace!(Tag, scope))
            .order_by(Tag::name.asc())
            .get(),
    )?;

    let project_ids: Vec<_> = projects.iter().map(|project| project.id).collect();
    let services = Service::query()
        .filter(Service::project_id.is_in(project_ids))
        .order_by(Service::id.asc())
        .get()
        .await?;
    let server_statuses: HashMap<u64, ServerStatus> = Server::query()
        .filter(
            Server::id.is_in(
                services
                    .iter()
                    .filter_map(|service| service.server_id)
                    .collect::<Vec<_>>(),
            ),
        )
        .get()
        .await?
        .into_iter()
        .map(|server| (server.id, server.status))
        .collect();
    let mut services = services
        .into_iter()
        .fold(HashMap::<u64, Vec<ServiceSummary>>::new(), |mut grouped, service| {
            let server_status = service.server_id.and_then(|id| server_statuses.get(&id).copied());
            grouped
                .entry(service.project_id)
                .or_default()
                .push(ServiceSummary::new(service, server_status));
            grouped
        });
    let projects: Vec<_> = projects
        .into_iter()
        .map(|project| ProjectCardView {
            service_summaries: services.remove(&project.id).unwrap_or_default(),
            project,
        })
        .collect();

    Ok(inertia::render(
        "Projects",
        props! {
            projects => projects,
            tags => tags,
        },
    ))
}

pub async fn show(Authenticated(user): Authenticated<User>, project: Project) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    user.authorize(ProjectPolicy::view, &project).await?;

    let (services, servers, environments, git_providers, registries, vault_providers) = tokio::try_join!(
        project
            .services()
            .with(Service::server)
            .order_by(Service::id.desc())
            .get(),
        Server::query()
            .filter(crate::workspace_servers!(scope))
            .order_by(Server::id.desc())
            .get(),
        project.environments().order_by(Environment::id.asc()).get(),
        GitProvider::query()
            .filter(crate::in_workspace!(GitProvider, scope))
            .order_by(GitProvider::name.asc())
            .get(),
        Registry::query()
            .filter(crate::in_workspace!(Registry, scope))
            .order_by(Registry::name.asc())
            .get(),
        VaultProvider::query()
            .filter(crate::in_workspace!(VaultProvider, scope))
            .order_by(VaultProvider::name.asc())
            .get(),
    )?;

    let dependencies: Vec<_> = topology::project_edges(&services, &servers, &environments)
        .await?
        .into_iter()
        .map(|edge| ProjectDependency {
            source_service_id: edge.source_service_id,
            target_service_id: edge.target_service_id,
            env_key: edge.env_key,
        })
        .collect();
    let environment_views: Vec<EnvironmentView> = environments.into_iter().map(EnvironmentView::from).collect();
    let service_ids: Vec<_> = services.iter().map(|service| service.id).collect();
    let active_service_ids: HashSet<_> = Deployment::query()
        .filter(Deployment::service_id.is_in(service_ids) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
        .pluck(Deployment::service_id)
        .await?
        .into_iter()
        .collect();
    let service_views: Vec<_> = services
        .into_iter()
        .map(|service| ProjectServiceView {
            has_active_deployment: active_service_ids.contains(&service.id),
            service: ServiceView::new(service, &servers),
        })
        .collect();

    Ok(inertia::render(
        "ProjectShow",
        props! {
            project => project,
            services => service_views,
            dependencies => dependencies,
            servers => servers,
            environments => environment_views,
            gitProviders => crate::http::handlers::git_providers::to_views(git_providers),
            registries => registries,
            vaultProviders => crate::http::handlers::vault_providers::without_secrets(vault_providers),
        },
    ))
}

#[derive(Serialize)]
struct ProjectServiceView {
    #[serde(flatten)]
    service: ServiceView,
    has_active_deployment: bool,
}

/// One service calling another, with the name (never the value) of the variable that links them.
#[derive(Serialize)]
struct ProjectDependency {
    source_service_id: u64,
    target_service_id: u64,
    env_key: String,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SaveProject>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::active(&user).await?;
    actions::projects::create(&user, &workspace, &form).await?;

    Ok(redirect!(index).with("status", "Project created."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    project: Project,
    Valid(form): Valid<SaveProject>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::active(&user).await?;
    user.authorize(ProjectPolicy::update, &project).await?;
    actions::projects::update(&user, &workspace, project, &form).await?;

    Ok(redirect!(index).with("status", "Project updated."))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    project: Project,
    Query(query): Query<DeleteProjectQuery>,
) -> laravel::Result<Redirect> {
    user.authorize(ProjectPolicy::delete, &project).await?;
    let project_id = project.id;
    let mode = DeleteMode::from_force(query.force.unwrap_or(false));
    // The web page confirms that the services go with the project.
    let deleted = match actions::projects::delete(&user, project, true, mode).await? {
        Ok(deleted) => deleted,
        Err(refusal) => {
            let back = Redirect::back().with("status", refusal.to_string());
            return Ok(match refusal.reason {
                DeleteRefusal::HostUnreachable { .. } => back.with(
                    UNREACHABLE_DELETE,
                    UnreachableDelete::now(DeleteTarget::Project, project_id),
                ),
                _ => back,
            });
        }
    };

    let status = if deleted.warnings.is_empty() {
        "Project deleted.".to_string()
    } else {
        format!("Project deleted from the panel only. {}", deleted.warnings.join(" "))
    };
    Ok(redirect!(index).with("status", status))
}
