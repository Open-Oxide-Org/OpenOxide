use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::actions::domains::SavedDomain;
use crate::http::dto::api::domains::{DomainResource, PatchDomain};
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::dto::services::SaveServiceDomain;
use crate::models::{ServiceDomain, User};
use crate::services::dns::Dns;

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Params(service_id): Params<u64>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<DomainResource>>> {
    let service = lookup::service(&user, service_id).await?;
    let page = ServiceDomain::query()
        .filter(ServiceDomain::service_id.eq(service.id))
        .order_by(ServiceDomain::id.asc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Params(service_id): Params<u64>,
    gateway: Inject<Dns>,
    Valid(form): Valid<SaveServiceDomain>,
) -> laravel::Result<(StatusCode, Json<DomainResource>)> {
    let service = lookup::service(&user, service_id).await?;
    let saved = actions::domains::create(&user, &service, &gateway, &form).await?;

    Ok((StatusCode::CREATED, Json(resource(saved).await?)))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<DomainResource>> {
    let (domain, _) = lookup::domain(&user, id).await?;

    Ok(Json(domain.into()))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    gateway: Inject<Dns>,
    Valid(patch): Valid<PatchDomain>,
) -> laravel::Result<Json<DomainResource>> {
    let (domain, service) = lookup::domain(&user, id).await?;
    let form = patch.onto(&domain);
    let saved = actions::domains::update(&user, &service, &gateway, domain, &form).await?;

    Ok(Json(resource(saved).await?))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let (domain, service) = lookup::domain(&user, id).await?;
    actions::domains::delete(&user, &service, domain).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Read back, so column defaults and timestamps are what a later `GET` answers.
async fn resource(saved: SavedDomain) -> laravel::Result<DomainResource> {
    let mut resource = DomainResource::from(ServiceDomain::find_or_fail(saved.domain.id).await?);
    resource.dns_note = saved.dns_note;
    Ok(resource)
}
