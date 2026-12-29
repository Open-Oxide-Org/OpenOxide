//! Project changes, shared by every surface. Callers authorize the project first.

use std::collections::BTreeSet;
use std::fmt;

use laravel::db;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;
use serde_json::json;

use crate::actions;
use crate::actions::services::{DeleteMode, DeleteRefusal, UnreachableHosts};
use crate::events::{AuditRecorded, AuditResource, DashboardInvalidated, DashboardScope};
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

    AuditRecorded::on(user, "project.created", (AuditResource::Project, &created.project.name)).await;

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
    AuditRecorded::on(user, "project.updated", (AuditResource::Project, &project.name))
        .changes(changes)
        .await;

    Ok(project)
}

#[derive(Debug, Default)]
pub struct DeletedProject {
    /// One per unreachable server a forced delete left uncleared.
    pub warnings: Vec<String>,
}

/// Why the project was kept: the first service that could not be deleted.
#[derive(Debug)]
pub struct ProjectRefusal {
    pub service: String,
    pub reason: DeleteRefusal,
}

impl fmt::Display for ProjectRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Delete failed for {}: {}", self.service, self.reason)
    }
}

/// Deletes the project. Without `cascade`, one that still has services answers 409
/// `project_not_empty`. With it, each service is taken off its host first; `Err` says which one
/// could not be, and the project stays.
pub async fn delete(
    user: &User,
    project: Project,
    cascade: bool,
    mode: DeleteMode,
) -> laravel::Result<Result<DeletedProject, ProjectRefusal>> {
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
    let mut unreachable = UnreachableHosts::default();
    let mut skipped_services = Vec::new();
    let mut skipped_hosts = BTreeSet::new();
    // The database cascade would drop the services and leave their containers running.
    for service in services {
        let service_name = service.name.clone();
        match actions::services::delete(service, false, mode, &mut unreachable).await? {
            Ok(deleted) => {
                if let Some(server) = deleted.skipped_host {
                    skipped_services.push(service_name);
                    skipped_hosts.insert(server);
                }
            }
            Err(reason) => {
                // Forced deletions before this one are already gone; keep them on record.
                if !skipped_services.is_empty() {
                    record_deletion(user, "project.services_force_deleted", &name, &skipped_services).await;
                }
                return Ok(Err(ProjectRefusal {
                    service: service_name,
                    reason,
                }));
            }
        }
    }
    project.delete().await?;

    record_deletion(user, "project.deleted", &name, &skipped_services).await;

    Ok(Ok(DeletedProject {
        warnings: skipped_hosts
            .iter()
            .map(|server| actions::services::skipped_warning(server))
            .collect(),
    }))
}

async fn record_deletion(user: &User, action: &str, project: &str, skipped_services: &[String]) {
    let mut audit = AuditRecorded::on(user, action, (AuditResource::Project, project));
    if !skipped_services.is_empty() {
        let metadata = json!({ "forced": true, "skipped_host_cleanup": skipped_services });
        audit = audit.detail(metadata.to_string());
    }
    audit.await;
}
