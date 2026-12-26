use std::collections::{HashMap, HashSet};

use laravel::auth::Authenticated;
use laravel::db;
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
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
pub mod service_domain_validations;
pub mod service_domain_zone_syncs;
pub mod service_domain_zones;
pub mod service_drops;
pub mod service_links;
pub mod service_resources;
pub mod service_scalings;
pub mod service_swarm;
pub mod service_swarm_rollbacks;
pub mod service_swarm_tasks;
pub mod services;

use crate::actions;
use crate::events::{AuditRecorded, DashboardInvalidated, DashboardScope};
use crate::http::dto::environments::EnvironmentView;
use crate::http::dto::projects::{ProjectCardView, SaveProject, ServiceSummary};
use crate::http::dto::services::ServiceView;
use crate::models::{
    AuditChange, Deployment, DeploymentStatus, Environment, GitProvider, Project, ProjectPolicy, Registry, Server,
    ServerStatus, Service, Tag, User, VaultProvider, Workspace,
};
use crate::services::topology;

fn slugify(input: &str) -> String {
    let slug = input.slug();
    if slug.is_empty() { "project".to_string() } else { slug }
}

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

async fn resolve_tag_ids(user_id: u64, tag_ids: &[u64], tag_names: &[String]) -> laravel::Result<Vec<u64>> {
    let mut attach_ids: Vec<u64> = Vec::new();
    if !tag_ids.is_empty() {
        let valid_tags = Tag::query()
            .filter(Tag::user_id.eq(user_id) & Tag::id.is_in(tag_ids))
            .get()
            .await?;
        attach_ids.extend(valid_tags.into_iter().map(|t| t.id));
    }

    if !tag_names.is_empty() {
        let existing_tags = Tag::query().filter(Tag::user_id.eq(user_id)).get().await?;
        for name in tag_names {
            if name.len() > 60 {
                continue;
            }
            if let Some(found) = existing_tags.iter().find(|t| t.name.eq_ignore_ascii_case(name)) {
                if !attach_ids.contains(&found.id) {
                    attach_ids.push(found.id);
                }
            } else {
                let created = create!(Tag {
                    user_id: user_id,
                    name: name,
                    color: "#3b82f6",
                    description: None::<String>,
                })
                .await?;
                if !attach_ids.contains(&created.id) {
                    attach_ids.push(created.id);
                }
            }
        }
    }

    Ok(attach_ids)
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SaveProject>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    let slug = slugify(&form.name);
    if Project::query()
        .filter(crate::in_workspace!(Project, scope) & Project::slug.eq(&slug))
        .exists()
        .await?
    {
        invalid!(name => "A project with this name already exists.");
    }

    let project = db::transaction(async |_| {
        let project = create!(Project {
            user_id: user.id,
            workspace_id: Some(workspace.id()),
            name: &form.name,
            slug: &slug,
            description: form.description.as_deref(),
        })
        .await?;

        create!(Environment {
            project_id: project.id,
            name: "production",
            description: Some("Default production environment".to_string()),
        })
        .await?;

        let attach_ids = resolve_tag_ids(user.id, &form.tag_ids, &form.tag_names).await?;
        if !attach_ids.is_empty() {
            project.tags().attach(&attach_ids).await?;
        }

        Ok(project)
    })
    .await?;

    AuditRecorded::emit(
        &user,
        "project.created",
        "deployments",
        "project",
        Some(project.name.as_str()),
        None,
    )
    .await;

    Ok(redirect!(index).with("status", "Project created."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    mut project: Project,
    Valid(form): Valid<SaveProject>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    user.authorize(ProjectPolicy::update, &project).await?;

    let slug = slugify(&form.name);
    if slug != project.slug
        && Project::query()
            .filter(crate::in_workspace!(Project, scope) & Project::slug.eq(&slug))
            .exists()
            .await?
    {
        invalid!(name => "A project with this name already exists.");
    }

    let before = project.clone();
    let tags_before = project.tags().get().await?;
    db::transaction(async |_| {
        update!(project {
            name: &form.name,
            slug: &slug,
            description: form.description.as_deref(),
        })
        .await?;

        let sync_ids = resolve_tag_ids(user.id, &form.tag_ids, &form.tag_names).await?;
        project.tags().sync(&sync_ids).await?;

        DashboardInvalidated::new(user.id, DashboardScope::Projects, Some(project.id))
            .for_project(project.id)
            .after_commit()
            .await;
        Ok(())
    })
    .await?;

    let mut changes = AuditChange::between(&before, &project).await;
    changes.extend(AuditChange::tags(&tags_before, &project.tags().get().await?));
    AuditRecorded::emit_changed(
        &user,
        "project.updated",
        "deployments",
        "project",
        Some(project.name.as_str()),
        None,
        changes,
    )
    .await;

    Ok(redirect!(index).with("status", "Project updated."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, project: Project) -> laravel::Result<Redirect> {
    user.authorize(ProjectPolicy::delete, &project).await?;
    let name = project.name.clone();
    // The database cascade would drop the services and leave their containers running.
    for service in Service::query()
        .filter(Service::project_id.eq(project.id))
        .get()
        .await?
    {
        let service_name = service.name.clone();
        if let Err(reason) = actions::services::delete(service, false).await? {
            return Ok(Redirect::back().with("status", format!("Delete failed for {service_name}: {reason}")));
        }
    }
    project.delete().await?;

    AuditRecorded::emit(&user, "project.deleted", "deployments", "project", Some(&name), None).await;

    Ok(redirect!(index).with("status", "Project deleted."))
}
