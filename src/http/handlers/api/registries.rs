use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::registries::RegistryResource;
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::dto::registries::{StoreRegistry, UpdateRegistry};
use crate::models::{Registry, User, Workspace};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<RegistryResource>>> {
    let scope = Workspace::active(&user).await?.scope();
    let page = Registry::query()
        .filter(crate::in_workspace!(Registry, scope))
        .order_by(Registry::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<RegistryResource>> {
    Ok(Json(lookup::registry(&user, id).await?.into()))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreRegistry>,
) -> laravel::Result<(StatusCode, Json<RegistryResource>)> {
    lookup::ensure_server(&user, form.server_id).await?;
    let registry = actions::registries::create(&user, &form).await?;
    let registry = Registry::query().find_or_fail(registry.id).await?;

    Ok((StatusCode::CREATED, Json(registry.into())))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<UpdateRegistry>,
) -> laravel::Result<Json<RegistryResource>> {
    let registry = lookup::registry(&user, id).await?;
    let sent_server = form.server_id.present().copied().flatten();
    lookup::ensure_server(&user, sent_server.filter(|server| Some(*server) != registry.server_id)).await?;
    let registry = actions::registries::update(&user, registry, &form).await?;

    Ok(Json(registry.into()))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let registry = lookup::registry(&user, id).await?;
    actions::registries::delete(&user, registry).await??;

    Ok(StatusCode::NO_CONTENT)
}
