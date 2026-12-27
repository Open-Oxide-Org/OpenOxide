use axum::Extension;
use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::mounts::{MountResource, PatchMount};
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::dto::services::SaveServiceMount;
use crate::http::guards::ApiAccess;
use crate::models::{ServiceMount, TokenScope, User};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(service_id): Params<u64>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<MountResource>>> {
    let service = lookup::service(&user, service_id).await?;
    let page = ServiceMount::query()
        .filter(ServiceMount::service_id.eq(service.id))
        .order_by(ServiceMount::id.asc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;
    let next_page_token = page.next_cursor().map(|cursor| cursor.to_string());
    let results = page
        .into_items()
        .into_iter()
        .map(|mount| resource(mount, &access))
        .collect();

    Ok(Json(ResultList {
        results,
        next_page_token,
    }))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<MountResource>> {
    let (mount, _) = lookup::mount(&user, id).await?;

    Ok(Json(resource(mount, &access)))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(service_id): Params<u64>,
    Valid(form): Valid<SaveServiceMount>,
) -> laravel::Result<(StatusCode, Json<MountResource>)> {
    let service = lookup::service(&user, service_id).await?;
    let mount = actions::mounts::create(&user, &service, &form).await?;
    let mount = ServiceMount::find_or_fail(mount.id).await?;

    Ok((StatusCode::CREATED, Json(resource(mount, &access))))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
    Valid(patch): Valid<PatchMount>,
) -> laravel::Result<Json<MountResource>> {
    let (mount, service) = lookup::mount(&user, id).await?;
    let form = patch.onto(&mount);
    let mount = actions::mounts::update(&user, &service, mount, &form).await?;

    Ok(Json(resource(mount, &access)))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let (mount, _) = lookup::mount(&user, id).await?;
    actions::mounts::delete(&user, mount).await?;

    Ok(StatusCode::NO_CONTENT)
}

fn resource(mount: ServiceMount, access: &ApiAccess) -> MountResource {
    MountResource::new(mount, access.allows(TokenScope::Secrets))
}
