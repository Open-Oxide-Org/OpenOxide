use std::collections::HashMap;

use axum::Extension;
use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;
use laravel::validation::ValidRequest;

use super::lookup;
use crate::actions;
use crate::actions::services::DeleteMode;
use crate::actions::services::NewService;
use crate::http::dto::api::services::{CreateServiceOptions, ListServicesQuery, ServiceResource};
use crate::http::dto::errors::ApiError;
use crate::http::dto::pagination::{ResultList, page_size};
use crate::http::dto::services::{DeleteServiceQuery, StoreService, UpdateService};
use crate::http::guards::ApiAccess;
use crate::models::{
    Deployment, DeploymentStatus, Project, ProjectPolicy, Server, Service, ServicePolicy, TokenScope, User, Workspace,
};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Query(q): Query<ListServicesQuery>,
) -> laravel::Result<Json<ResultList<ServiceResource>>> {
    let scope = Workspace::active(&user).await?.scope();
    let mut query = Service::query().filter(Service::project.exists_where(crate::in_workspace!(Project, scope)));
    if let Some(id) = q.project_id {
        query = query.filter(Service::project_id.eq(id));
    }
    if let Some(id) = q.environment_id {
        query = query.filter(Service::environment_id.eq(Some(id)));
    }
    if let Some(id) = q.server_id {
        query = query.filter(Service::server_id.eq(Some(id)));
    }
    if let Some(name) = q.name.as_deref() {
        query = query.filter(Service::name.eq(name));
    }
    let page = query
        .order_by(Service::id.desc())
        .cursor_paginate(page_size(q.max_page_size))
        .cursor(q.page_token.as_deref())
        .await?;
    let next_page_token = page.next_cursor().map(|cursor| cursor.to_string());
    let results = resources(page.into_items().into_iter().collect(), &access).await?;

    Ok(Json(ResultList {
        results,
        next_page_token,
    }))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<ServiceResource>> {
    let service = lookup::service(&user, id).await?;

    Ok(Json(resource(service.id, &access).await?))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(project_id): Params<u64>,
    input: ValidRequest<StoreService>,
) -> laravel::Result<(StatusCode, Json<ServiceResource>)> {
    let (_, project) = lookup::project(&user, project_id).await?;
    user.authorize(ProjectPolicy::update, &project).await?;
    let (definition, request) = input.into_parts();
    lookup::ensure_server(&user, definition.server_id).await?;
    let settings: UpdateService = request.parse()?;
    let options: CreateServiceOptions = request.parse()?;

    let new = NewService {
        definition,
        settings: Some(settings),
        request_id: options.request_id.clone(),
    };
    let service = actions::services::create(&user, &project, new).await?;

    Ok((StatusCode::CREATED, Json(resource(service.id, &access).await?)))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
    Valid(form): Valid<UpdateService>,
) -> laravel::Result<Json<ServiceResource>> {
    let service = lookup::service(&user, id).await?;
    lookup::ensure_server(&user, form.server_id.present().copied().flatten()).await?;
    let saved = actions::services::update(&user, service, form).await?;

    let mut body = resource(saved.service.id, &access).await?;
    body.note = saved.note;
    Ok(Json(body))
}

/// 204, or 200 with what the host could not clean up.
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Query(q): Query<DeleteServiceQuery>,
) -> laravel::Result<Response> {
    let service = lookup::service(&user, id).await?;
    user.authorize(ServicePolicy::delete, &service).await?;

    let mode = DeleteMode::from_force(q.force.unwrap_or(false));
    match actions::services::destroy(&user, service, q.remove_volumes.unwrap_or(false), mode).await? {
        Ok(deleted) if deleted.warnings.is_empty() => Ok(StatusCode::NO_CONTENT.into_response()),
        Ok(deleted) => Ok(Json(serde_json::json!({ "warnings": deleted.warnings })).into_response()),
        Err(refusal) => Err(ApiError::response(
            StatusCode::CONFLICT,
            refusal.code(),
            refusal.to_string(),
        )),
    }
}

/// The stored service as this token may see it.
pub(super) async fn resource(id: u64, access: &ApiAccess) -> laravel::Result<ServiceResource> {
    let service = Service::query().find_or_fail(id).await?;
    let mut resources = resources(vec![service], access).await?;
    resources.pop().ok_or_else(ApiError::not_found)
}

async fn resources(services: Vec<Service>, access: &ApiAccess) -> laravel::Result<Vec<ServiceResource>> {
    let server_ids: Vec<_> = services.iter().filter_map(|service| service.server_id).collect();
    let servers: HashMap<_, _> = Server::query()
        .filter(Server::id.is_in(server_ids))
        .get()
        .await?
        .into_iter()
        .map(|server| (server.id, server.status))
        .collect();
    let service_ids: Vec<_> = services.iter().map(|service| service.id).collect();
    let active: HashMap<_, _> = Deployment::query()
        .filter(Deployment::service_id.is_in(service_ids) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
        .get()
        .await?
        .into_iter()
        .map(|deployment| (deployment.service_id, deployment.id))
        .collect();
    let secrets = access.allows(TokenScope::Secrets);

    Ok(services
        .into_iter()
        .map(|service| {
            let server_status = service.server_id.and_then(|id| servers.get(&id).copied());
            let deployment = active.get(&service.id).copied();
            ServiceResource::new(service, secrets, server_status, deployment)
        })
        .collect())
}
