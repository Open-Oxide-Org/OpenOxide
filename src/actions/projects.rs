//! Project changes, shared by every surface. Callers authorize the project first.

use laravel::db;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;

use crate::actions;
use crate::events::{AuditRecorded, DashboardInvalidated, DashboardScope};
use crate::http::dto::errors::ApiError;
use crate::http::dto::projects::SaveProject;
use crate::models::{ActiveWorkspace, AuditChange, Environment, Project, Scope, Service, Tag, User};

const DEFAULT_TAG_COLOR: &str = "#3b82f6";

#[derive(Serialize)]
pub struct CreatedProject {
    pub project: Project,
    pub default_environment_id: u64,
}

fn slugify(input: &str) -> String {
    let slug = input.slug();
    if slug.is_empty() { "project".to_string() } else { slug }
}

async fn ensure_slug_is_free(scope: Scope, slug: &str) -> laravel::Result<()> {
    if Project::query()
        .filter(crate::in_workspace!(Project, scope) & Project::slug.eq(slug))
        .exists()
        .await?
    {
        invalid!(name => "A project with this name already exists.");
    }
    Ok(())
}

/// The workspace's tags among `tag_ids`, plus one per name, creating those it does not have yet.
async fn resolve_tag_ids(
    user_id: u64,
    workspace: &ActiveWorkspace,
    tag_ids: &[u64],
    tag_names: &[String],
) -> laravel::Result<Vec<u64>> {
    if tag_ids.is_empty() && tag_names.is_empty() {
        return Ok(Vec::new());
    }
    let scope = workspace.scope();
    let mut tags = Tag::query().filter(crate::in_workspace!(Tag, scope)).get().await?;
    let mut attach_ids: Vec<u64> = tags
        .iter()
        .map(|tag| tag.id)
        .filter(|id| tag_ids.contains(id))
        .collect();

    for name in tag_names.iter().filter(|name| name.len() <= 60) {
        let id = match tags.iter().find(|tag| tag.name.eq_ignore_ascii_case(name)) {
            Some(found) => found.id,
            None => {
                let created = create!(Tag {
                    user_id: user_id,
                    workspace_id: Some(workspace.id()),
                    name: name,
                    color: DEFAULT_TAG_COLOR,
                    description: None::<String>,
                })
                .await?;
                let id = created.id;
                tags.push(created);
                id
            }
        };
        if !attach_ids.contains(&id) {
            attach_ids.push(id);
        }
    }

    Ok(attach_ids)
}

/// Creates the project together with its `production` environment.
pub async fn create(user: &User, workspace: &ActiveWorkspace, form: &SaveProject) -> laravel::Result<CreatedProject> {
    let slug = slugify(&form.name);
    ensure_slug_is_free(workspace.scope(), &slug).await?;

    let created = db::transaction(async |_| {
        let project = create!(Project {
            user_id: user.id,
            workspace_id: Some(workspace.id()),
            name: &form.name,
            slug: &slug,
            description: form.description.as_deref(),
        })
        .await?;

        let environment = create!(Environment {
            project_id: project.id,
            name: "production",
            description: Some("Default production environment".to_string()),
        })
        .await?;

        let attach_ids = resolve_tag_ids(user.id, workspace, &form.tag_ids, &form.tag_names).await?;
        if !attach_ids.is_empty() {
            project.tags().attach(&attach_ids).await?;
        }

        Ok(CreatedProject {
            project,
            default_environment_id: environment.id,
        })
    })
    .await?;

    AuditRecorded::emit(
        user,
        "project.created",
        "deployments",
        "project",
        Some(created.project.name.as_str()),
        None,
    )
    .await;

    Ok(created)
}

pub async fn update(
    user: &User,
    workspace: &ActiveWorkspace,
    mut project: Project,
    form: &SaveProject,
) -> laravel::Result<Project> {
    let slug = slugify(&form.name);
    if slug != project.slug {
        ensure_slug_is_free(workspace.scope(), &slug).await?;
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

        let sync_ids = resolve_tag_ids(user.id, workspace, &form.tag_ids, &form.tag_names).await?;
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
        user,
        "project.updated",
        "deployments",
        "project",
        Some(project.name.as_str()),
        None,
        changes,
    )
    .await;

    Ok(project)
}

/// Deletes the project. Without `cascade`, one that still has services answers 409
/// `project_not_empty`. With it, each service is taken off its host first; `Err` is the reason one
/// could not be, and the project stays.
pub async fn delete(user: &User, project: Project, cascade: bool) -> laravel::Result<Result<(), String>> {
    let services = Service::query()
        .filter(Service::project_id.eq(project.id))
        .get()
        .await?;
    if !cascade && !services.is_empty() {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "project_not_empty",
            format!("This project still has {} service(s).", services.len()),
        ));
    }

    let name = project.name.clone();
    // The database cascade would drop the services and leave their containers running.
    for service in services {
        let service_name = service.name.clone();
        if let Err(reason) = actions::services::delete(service, false).await? {
            return Ok(Err(format!("Delete failed for {service_name}: {reason}")));
        }
    }
    project.delete().await?;

    AuditRecorded::emit(user, "project.deleted", "deployments", "project", Some(&name), None).await;

    Ok(Ok(()))
}
