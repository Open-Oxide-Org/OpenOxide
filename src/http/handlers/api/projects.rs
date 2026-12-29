use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::actions::services::DeleteMode;
use crate::http::dto::api::projects::{CreatedProjectResource, DeleteProjectQuery, PatchProject, ProjectResource};
use crate::http::dto::errors::ApiError;
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::dto::projects::SaveProject;
use crate::models::{Project, ProjectPolicy, User, Workspace};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<ProjectResource>>> {
    let scope = Workspace::active(&user).await?.scope();
    let page = Project::query()
        .filter(crate::in_workspace!(Project, scope))
        .with(Project::tags)
        .order_by(Project::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;
    let next_page_token = page.next_cursor().map(|cursor| cursor.to_string());
    let results = page
        .into_items()
        .into_iter()
        .map(|project| {
            let tags = project.tags.iter().cloned().collect();
            ProjectResource::new(project, tags)
        })
        .collect();

    Ok(Json(ResultList {
        results,
        next_page_token,
    }))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<ProjectResource>> {
    let (_, project) = lookup::project(&user, id).await?;

    Ok(Json(resource(project).await?))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SaveProject>,
) -> laravel::Result<(StatusCode, Json<CreatedProjectResource>)> {
    let workspace = Workspace::active(&user).await?;
    let created = actions::projects::create(&user, &workspace, &form).await?;
    let body = CreatedProjectResource {
        default_environment_id: created.default_environment_id,
        project: resource(created.project).await?,
    };

    Ok((StatusCode::CREATED, Json(body)))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(patch): Valid<PatchProject>,
) -> laravel::Result<Json<ProjectResource>> {
    let (workspace, project) = lookup::project(&user, id).await?;
    user.authorize(ProjectPolicy::update, &project).await?;

    let (tag_ids, tag_names) = if patch.tag_ids.is_missing() && patch.tag_names.is_missing() {
        let current = project.tags().get().await?;
        (current.iter().map(|tag| tag.id).collect(), Vec::new())
    } else {
        (
            patch.tag_ids.present().cloned().unwrap_or_default(),
            patch.tag_names.present().cloned().unwrap_or_default(),
        )
    };
    let form = SaveProject {
        name: patch.name.present().unwrap_or(&project.name).clone(),
        description: patch.description.present().unwrap_or(&project.description).clone(),
        tag_ids,
        tag_names,
    };
    let project = actions::projects::update(&user, &workspace, project, &form).await?;

    Ok(Json(resource(project).await?))
}

/// 204, or 200 with what a forced delete left on unreachable servers.
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Query(q): Query<DeleteProjectQuery>,
) -> laravel::Result<Response> {
    let (_, project) = lookup::project(&user, id).await?;
    user.authorize(ProjectPolicy::delete, &project).await?;
    let mode = DeleteMode::from_force(q.force.unwrap_or(false));
    match actions::projects::delete(&user, project, q.cascade.unwrap_or(false), mode).await? {
        Ok(deleted) if deleted.warnings.is_empty() => Ok(StatusCode::NO_CONTENT.into_response()),
        Ok(deleted) => Ok(Json(serde_json::json!({ "warnings": deleted.warnings })).into_response()),
        Err(refusal) => Err(ApiError::response(
            StatusCode::CONFLICT,
            refusal.reason.code(),
            refusal.to_string(),
        )),
    }
}

async fn resource(project: Project) -> laravel::Result<ProjectResource> {
    let tags = project.tags().get().await?;
    Ok(ProjectResource::new(project, tags.into_iter().collect()))
}
